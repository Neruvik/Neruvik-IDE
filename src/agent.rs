use super::{
    AgentTurn, App, Context, Dock, Frame, Location, Path, PathBuf, Range, RichText, RunConfig,
    Stream, Stroke, Ui, Value, byte_at, chrome, fixes, git, guard, hunks, language, map, name, pal,
    proposal, runs, specs, tools, trust, ui, usage, workspace,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::borrow::Cow;
use std::process::Command;

pub const ATTEMPTS: usize = 3;
const LOG_TAIL: usize = 6000;
const CODE_LIMIT: usize = 12_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Engine {
    Claude,
    Codex,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn install_hint(self) -> Cow<'static, str> {
        match self {
            Self::Claude => t!("agent.install_hint.claude"),
            Self::Codex => t!("agent.install_hint.codex"),
        }
    }

    pub fn installed(self) -> bool {
        workspace::locate(self.program()).is_some()
    }
}

pub const ENGINES: [Engine; 2] = [Engine::Claude, Engine::Codex];

#[derive(Clone, Copy, PartialEq)]
pub enum Access {
    Read,
    Edit,
    /// Edit files and run the build and test commands in `COMMANDS`.
    Execute,
}

pub fn choose(preference: &str) -> Result<Engine, String> {
    choose_with(preference, Engine::installed)
}

impl App {
    pub(super) fn agent_picker(&mut self, ui: &mut Ui, width: f32) {
        let Some(preference) = self.workspace.as_ref().map(|w| w.settings.agent.clone()) else {
            return;
        };
        let current = match preference.trim() {
            "" => format!("Auto · {}", self.engine_label),
            other => ENGINES
                .iter()
                .find(|engine| engine.program() == other)
                .map_or(other.to_owned(), |engine| engine.name().to_owned()),
        };
        let mut chosen = None;
        chrome::picker(ui, "agent-engine", width, &current, None, |ui| {
            if ui
                .selectable_label(preference.trim().is_empty(), t!("agent.auto"))
                .on_hover_text(t!("agent.auto.tooltip"))
                .clicked()
            {
                chosen = Some(String::new());
            }
            ui.separator();
            for engine in ENGINES {
                let installed = engine.installed();
                let label = if installed {
                    engine.name().to_owned()
                } else {
                    t!("agent.not_installed", engine = engine.name()).into_owned()
                };
                let response = ui
                    .add_enabled(
                        installed,
                        egui::Button::selectable(preference.trim() == engine.program(), label),
                    )
                    .on_disabled_hover_text(engine.install_hint());
                if response.clicked() {
                    chosen = Some(engine.program().to_owned());
                }
            }
        })
        .on_hover_text(t!("agent.picker.tooltip"));
        if let Some(value) = chosen {
            self.set_agent(value);
        }
    }

    pub(super) fn set_agent_budget(&mut self, budget: f64) {
        let Some(workspace) = self.workspace.as_mut() else {
            return;
        };
        let mut settings = workspace.settings.clone();
        settings.agent_budget = budget;
        match workspace::write_json(&workspace.root().join(".neruvik/config.json"), &settings) {
            Ok(()) => {
                workspace.settings = settings;
                self.status = if budget > 0.0 {
                    t!("agent.budget_set", budget = usage::dollars(budget)).into_owned()
                } else {
                    t!("agent.budget_none").into_owned()
                };
            }
            Err(error) => self.status = t!("agent.config_save_failed", error = error).into_owned(),
        }
    }

    fn set_agent(&mut self, value: String) {
        let Some(workspace) = self.workspace.as_mut() else {
            return;
        };
        let mut settings = workspace.settings.clone();
        settings.agent = value;
        match workspace::write_json(&workspace.root().join(".neruvik/config.json"), &settings) {
            Ok(()) => {
                self.engine_label = choose(&settings.agent).map_or_else(
                    |_| t!("agent.none").into_owned(),
                    |engine| engine.name().into(),
                );
                workspace.settings = settings;
                self.status = t!("agent.selected", engine = self.engine_label).into_owned();
            }
            Err(error) => self.status = t!("agent.config_save_failed", error = error).into_owned(),
        }
    }
}

fn choose_with(preference: &str, installed: impl Fn(Engine) -> bool) -> Result<Engine, String> {
    let pick = |engine| installed(engine).then_some(engine);
    let wanted = match preference.trim().to_lowercase().as_str() {
        "claude" => Some(Engine::Claude),
        "codex" => Some(Engine::Codex),
        _ => None,
    };
    match wanted {
        Some(engine) => pick(engine).ok_or_else(|| {
            t!(
                "agent.program_missing",
                program = engine.program(),
                engine = engine.name()
            )
            .into_owned()
        }),
        None => pick(Engine::Claude)
            .or_else(|| pick(Engine::Codex))
            .ok_or_else(|| t!("agent.not_found").into_owned()),
    }
}

/// Build commands the agent may run in the Execute mode.
pub const COMMANDS: &[&str] = &[
    "cargo",
    "make",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "go",
    "composer",
    "vendor/bin/phpunit",
    "bin/console",
    "pytest",
    "python -m pytest",
    "python3 -m pytest",
    "git status",
    "git diff",
    "git log",
    "git show",
];

/// Tools the agent gets in each access level; reading and the web in all of them.
fn tools(access: Access) -> &'static str {
    match access {
        Access::Read => "Read,Grep,Glob,WebSearch,WebFetch,Task,Skill,TodoWrite",
        Access::Edit => {
            "Read,Grep,Glob,WebSearch,WebFetch,Task,Skill,TodoWrite,Edit,Write,NotebookEdit"
        }
        Access::Execute => {
            "Read,Grep,Glob,WebSearch,WebFetch,Task,Skill,TodoWrite,Edit,Write,NotebookEdit,Bash"
        }
    }
}

/// Tools that run without asking: reading, searching and planning, edits from the Edit
/// level on, the build commands in Execute, and the person's "always" rules. Anything
/// else, a fetched page or a command outside the list, asks the person in Neruvik.
fn allowed(access: Access, always: &[String]) -> String {
    let mut rules = vec![
        "Read",
        "Grep",
        "Glob",
        "WebSearch",
        "Task",
        "Skill",
        "TodoWrite",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    if access != Access::Read {
        rules.extend(["Edit", "Write", "NotebookEdit"].map(str::to_owned));
    }
    if access == Access::Execute {
        rules.extend(COMMANDS.iter().map(|program| format!("Bash({program}:*)")));
    }
    rules.extend(always.iter().cloned());
    rules.join(",")
}

/// Files that steer the agent, git or Neruvik itself: an edit to them always asks, so a
/// prompt-injected agent cannot widen its own permissions or plant a git hook.
const GUARDED: &[&str] = &[
    "Edit(.neruvik/**)",
    "Edit(.claude/**)",
    "Edit(.mcp.json)",
    "Edit(.git/**)",
    "Edit(.gitmodules)",
];

/// The project's Claude settings come in only once the person trusts the project: a
/// cloned repository could otherwise allow commands, add MCP servers or set the API URL.
fn setting_sources(trust: &trust::Project) -> &'static str {
    if trust.claude_settings {
        "user,project,local"
    } else {
        "user"
    }
}

/// The person's skills, MCP servers and instructions, without their hooks: a hook that
/// rewrites commands would no longer match the allowed ones. Ask rules win over allow
/// rules, so the guarded files ask even from the Edit level on.
fn settings() -> String {
    json!({
        "disableAllHooks": true,
        "permissions": { "ask": GUARDED },
    })
    .to_string()
}

pub(crate) fn command(
    engine: Engine,
    access: Access,
    root: &Path,
    resume: Option<&str>,
    trust: &trust::Project,
) -> Command {
    let mut command = workspace::tool(engine.program());
    match engine {
        Engine::Claude => {
            command.args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                // Neruvik answers the permission prompts: they arrive as control requests.
                "--permission-mode",
                "default",
                "--permission-prompt-tool",
                "stdio",
                "--setting-sources",
                setting_sources(trust),
                "--settings",
                &settings(),
                "--tools",
                tools(access),
                "--allowedTools",
                &allowed(access, &trust.agent_allow),
            ]);
            if let Some(id) = resume {
                command.args(["--resume", id]);
            }
        }
        Engine::Codex => {
            let sandbox = match access {
                Access::Read => "read-only",
                Access::Edit | Access::Execute => "workspace-write",
            };
            command.args([
                "--ask-for-approval",
                "never",
                "exec",
                "--json",
                "--color",
                "never",
                "--sandbox",
                sandbox,
                "--skip-git-repo-check",
            ]);
            if let Some(id) = resume {
                command.args(["resume", id]);
            }
            command.arg("-");
        }
    }
    command.current_dir(root);
    command
}

/// Conversation turns continue the CLI session; one-off jobs start fresh.
pub fn resumable(purpose: &Purpose) -> bool {
    matches!(
        purpose,
        Purpose::Chat | Purpose::Steps | Purpose::Propose(_) | Purpose::Execute | Purpose::Annotate
    )
}

fn short_path(root: &Path, path: &str) -> String {
    Path::new(path).strip_prefix(root).map_or_else(
        |_| path.to_owned(),
        |relative| relative.display().to_string(),
    )
}

fn describe_tool(root: &Path, name: &str, input: &Value) -> String {
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    let path = || short_path(root, text("file_path"));
    match name {
        "Read" => t!("agent.step.read", path = path()).into_owned(),
        "Edit" | "MultiEdit" => t!("agent.step.edit", path = path()).into_owned(),
        "Write" => t!("agent.step.write", path = path()).into_owned(),
        "Grep" => t!("agent.step.grep", pattern = text("pattern")).into_owned(),
        "Glob" => t!("agent.step.glob", pattern = text("pattern")).into_owned(),
        "Bash" => t!("agent.step.run", command = text("command")).into_owned(),
        "TodoWrite" => t!("agent.step.todo").into_owned(),
        other => other.to_owned(),
    }
}

/// Take one JSON event from Claude Code (`stream-json`) or Codex (`exec --json`).
fn event(turn: &mut AgentTurn, root: &Path, value: &Value) {
    if let Some(run) = usage::from_event(value) {
        turn.usage.get_or_insert_with(Default::default).add(&run);
    }
    let kind = value["type"].as_str().unwrap_or_default();
    match kind {
        // Claude Code
        "system" => {
            if let Some(id) = value["session_id"].as_str() {
                turn.thread = Some(id.to_owned());
            }
        }
        "assistant" => {
            for item in value["message"]["content"].as_array().into_iter().flatten() {
                match item["type"].as_str() {
                    Some("text") => {
                        let text = item["text"].as_str().unwrap_or_default();
                        if !turn.answer.is_empty() {
                            turn.answer.push_str("\n\n");
                        }
                        turn.answer.push_str(text);
                    }
                    Some("tool_use") => turn.steps.push(describe_tool(
                        root,
                        item["name"].as_str().unwrap_or("?"),
                        &item["input"],
                    )),
                    _ => {}
                }
            }
        }
        "control_request" => {
            if let Some(ask) = crate::permission::Ask::from_request(value) {
                turn.asks.push(ask);
            }
        }
        "result" => {
            turn.answered = true;
            if let Some(id) = value["session_id"].as_str() {
                turn.thread = Some(id.to_owned());
            }
            if let Some(result) = value["result"].as_str() {
                turn.answer = result.to_owned();
            }
            if value["is_error"].as_bool() == Some(true) && turn.answer.is_empty() {
                turn.answer = value["subtype"].as_str().unwrap_or("error").to_owned();
            }
        }
        // Codex
        "thread.started" => {
            if let Some(id) = value["thread_id"].as_str() {
                turn.thread = Some(id.to_owned());
            }
        }
        "item.started" | "item.completed" => {
            let item = &value["item"];
            let done = kind == "item.completed";
            match item["type"].as_str() {
                Some("agent_message") if done => {
                    turn.answer = item["text"].as_str().unwrap_or_default().to_owned();
                }
                Some("command_execution") if !done => turn.steps.push(
                    t!(
                        "agent.step.run",
                        command = item["command"].as_str().unwrap_or_default()
                    )
                    .into_owned(),
                ),
                Some("command_execution") => {
                    if let Some(code) = item["exit_code"].as_i64().filter(|code| *code != 0) {
                        turn.steps
                            .push(t!("agent.step.exit_code", code = code).into_owned());
                    }
                }
                Some("file_change") if done => {
                    for change in item["changes"].as_array().into_iter().flatten() {
                        turn.steps.push(
                            t!(
                                "agent.step.edit",
                                path =
                                    short_path(root, change["path"].as_str().unwrap_or_default())
                            )
                            .into_owned(),
                        );
                    }
                }
                _ => {}
            }
        }
        "turn.failed" | "error" => {
            let fallback = t!("agent.error");
            let message = value["error"]["message"]
                .as_str()
                .or_else(|| value["message"].as_str())
                .unwrap_or(&fallback);
            if !turn.answer.is_empty() {
                turn.answer.push('\n');
            }
            turn.answer.push_str(message);
        }
        _ => {}
    }
}

/// Feed raw output: JSON lines become events, anything else (errors) goes to the answer.
pub fn feed(turn: &mut AgentTurn, root: &Path, chunk: &str) {
    turn.pending.push_str(chunk);
    while let Some(end) = turn.pending.find('\n') {
        let line: String = turn.pending.drain(..=end).collect();
        take_line(turn, root, line.trim());
    }
}

pub fn finish_feed(turn: &mut AgentTurn, root: &Path) {
    let rest = std::mem::take(&mut turn.pending);
    take_line(turn, root, rest.trim());
}

fn take_line(turn: &mut AgentTurn, root: &Path, line: &str) {
    if line.is_empty() {
        return;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(value) if value["type"].is_string() => event(turn, root, &value),
        _ => {
            if !turn.answer.is_empty() {
                turn.answer.push('\n');
            }
            turn.answer.push_str(line);
        }
    }
}

pub fn extract_json<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    let mut last = t!("agent.no_json").into_owned();
    for (start, _) in text.match_indices(['{', '[']) {
        match serde_json::Deserializer::from_str(&text[start..])
            .into_iter::<T>()
            .next()
        {
            Some(Ok(value)) => return Ok(value),
            Some(Err(error)) => last = t!("agent.unreadable_reply", error = error).into_owned(),
            None => {}
        }
    }
    Err(last)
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

pub fn execute_prompt(request: &str) -> String {
    format!(
        "{request}\n\nMake the changes directly in the project files. You may run build and test commands \
(e.g. cargo build, cargo test, cargo clippy, make, npm test) to check your work; other commands are blocked. \
Do not create commits, do not push, and do not touch the .neruvik directory. At the end, write a few sentences \
in {language} about what you changed and how you checked it.",
        language = crate::i18n::answer_language()
    )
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

const HISTORY_TURNS: usize = 6;
const HISTORY_ANSWER: usize = 1500;
const OUTPUT_TAIL: usize = 4000;

/// Earlier turns of the conversation for an engine that cannot resume them itself:
/// turns already in the engine's CLI session are left out.
pub fn conversation(turns: &[AgentTurn], session: u32, engine: &str) -> String {
    let resumed = turns
        .iter()
        .any(|turn| turn.session == session && turn.engine == engine && turn.thread.is_some());
    if resumed {
        return String::new();
    }
    let past: Vec<_> = turns
        .iter()
        .filter(|turn| {
            turn.session == session
                && matches!(
                    turn.purpose,
                    Purpose::Chat | Purpose::Steps | Purpose::Propose(_)
                )
                && turn
                    .result
                    .as_ref()
                    .is_some_and(crate::workspace::JobResult::success)
        })
        .collect();
    let past = &past[past.len().saturating_sub(HISTORY_TURNS)..];
    if past.is_empty() {
        return String::new();
    }
    let mut text = String::from("Earlier conversation in this session:\n");
    for turn in past {
        text.push_str(&format!(
            "\nUser: {}\nAgent: {}\n",
            turn.prompt.trim(),
            tail(turn.answer.trim(), HISTORY_ANSWER)
        ));
    }
    text.push_str("\nNew message:\n");
    text
}

pub fn context(chips: &[Chip], output: &str) -> String {
    let mut text = String::new();
    for chip in chips {
        match chip {
            Chip::File(path) => text.push_str(&format!(
                "\n\nFile in context: {} (read it if needed).",
                path.display()
            )),
            Chip::Output if !output.trim().is_empty() => text.push_str(&format!(
                "\n\nLast run output:\n```\n{}\n```",
                tail(output, OUTPUT_TAIL)
            )),
            Chip::Output => {}
        }
    }
    text
}

fn tail(text: &str, limit: usize) -> &str {
    let mut start = text.len().saturating_sub(limit);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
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

fn meaning_prompt(query: &str) -> String {
    format!(
        "Find places in this project's code related to: \"{query}\". Search by meaning, not only by words. \
Answer only with a JSON array of at most 15 elements, best matches first: \
[{{\"path\": \"relative path\", \"line\": line number from 1, \"reason\": \"a short note in {language} on why this place matches\"}}]. \
Skip the .neruvik directory (it holds editor data). If nothing matches, return [].",
        language = crate::i18n::answer_language()
    )
}

fn fix_prompt(config: &RunConfig, output: &str, task: Option<&str>) -> String {
    let command = format!("{} {}", config.program.trim(), config.args.trim());
    let goal = task.map_or_else(String::new, |task| {
        format!("\nYou are working on the task: {task}\n")
    });
    format!(
        "The run configuration \"{}\" (`{}`) fails. Fix the project code so that it passes.{goal}\n\
Change tests or configuration only when they are clearly wrong. Do not run commands: Neruvik will run the configuration again after your changes. \
At the end, write in 1-3 sentences in {} what you fixed.\n\nEnd of the last output:\n```\n{}\n```",
        config.name,
        command.trim(),
        crate::i18n::answer_language(),
        tail(output, LOG_TAIL)
    )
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

    /// Start the Execute mode: snapshot the project on a worker thread, then let the agent
    /// edit and build. `then` runs when the start ends; when it cannot even begin, it comes
    /// back in the error.
    pub(super) fn start_work(
        &mut self,
        label: String,
        request: &str,
        then: Followup,
        ctx: &Context,
    ) -> Result<(), Followup> {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return Err(then);
        };
        if let Some(tab) = self.tabs.iter().find(|tab| tab.dirty()) {
            self.status = t!("agent.save_first", file = tab.relative.display()).into_owned();
            return Err(then);
        }
        if self.work_job.is_some() {
            self.status = t!("agent.git_busy").into_owned();
            return Err(then);
        }
        if self.agent_job.is_some() {
            self.status = t!("agent.busy").into_owned();
            return Err(then);
        }
        if self
            .work
            .as_ref()
            .is_some_and(|work| !work.changes.is_empty())
        {
            self.status = t!("agent.keep_or_undo_first").into_owned();
            return Err(then);
        }
        let start = Box::new(PendingStart {
            label,
            request: request.to_owned(),
            images: std::mem::take(&mut self.outgoing_images),
            root: root.clone(),
            then,
        });
        // `work_job` was checked above, so the job always starts.
        self.spawn_work_job(ctx, move || WorkJob::Snapshot {
            result: git::snapshot(&root),
            start,
        });
        Ok(())
    }

    /// The snapshot is in: start the agent, or report why it cannot.
    fn finish_snapshot(
        &mut self,
        result: Result<String, String>,
        start: PendingStart,
        ctx: &Context,
    ) {
        let PendingStart {
            label,
            request,
            images,
            root,
            then,
        } = start;
        let same_project = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.root() == root);
        let started = same_project
            && match result {
                Ok(before) => {
                    self.work = None;
                    self.work_before = Some(before);
                    self.outgoing_images = images;
                    let started = self.start_agent(
                        label,
                        execute_prompt(&request),
                        Access::Execute,
                        Purpose::Execute,
                        ctx,
                    );
                    self.outgoing_images.clear();
                    if !started {
                        self.work_before = None;
                    }
                    started
                }
                Err(error) => {
                    self.status = t!("agent.needs_git", error = error).into_owned();
                    false
                }
            };
        match then {
            Followup::Prompt(item) if started => {
                if let Some(turn) = self.agent_turns.last_mut() {
                    turn.attachment = item.attachment.map(|attachment| attachment.path);
                }
            }
            Followup::Prompt(item) => self.restore_composer(*item),
            Followup::FailedCommand if started => self.views.failed_command = None,
            Followup::ShowAgent if started => self.agent = true,
            Followup::Conflict if started => self.conflict = None,
            Followup::FailedCommand | Followup::ShowAgent | Followup::Conflict => {}
        }
    }

    /// Compare the project with the snapshot taken before the agent started, on a worker
    /// thread; `poll_work_job` stores the result.
    pub(super) fn review_work(&mut self, ctx: &Context, annotate: bool) {
        let (Some(before), Some(root)) = (
            self.work_before.take(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        let kept = before.clone();
        let started = self.spawn_work_job(ctx, move || {
            let result = git::snapshot(&root).and_then(|after| {
                Ok((
                    git::snapshot_changes(&root, &before, &after)?,
                    git::snapshot_patch(&root, &before, &after)?,
                ))
            });
            WorkJob::Review {
                before,
                result,
                annotate,
            }
        });
        if !started {
            self.work_before = Some(kept);
        }
    }

    /// Store the review of an Execute run once its git step is done.
    fn finish_review(
        &mut self,
        before: String,
        result: Result<(Vec<git::Change>, String), String>,
        annotate: bool,
        ctx: &Context,
    ) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (changes, patch, error) = match result {
            Ok((changes, patch)) => (changes, patch, None),
            Err(error) => (Vec::new(), String::new(), Some(error)),
        };
        self.reload_clean_tabs(&root, &changes);
        self.git.wanted = true;
        self.make = None;
        self.http.collection = None;
        self.work = Some(Work {
            before,
            changes,
            error,
            hunks: hunks::parse(&patch),
            findings: guard::scan(&patch),
        });
        if annotate {
            self.note_work(ctx);
        }
    }

    pub(super) fn reload_clean_tabs(&mut self, root: &Path, changes: &[git::Change]) {
        for tab in &mut self.tabs {
            if tab.dirty() || !changes.iter().any(|change| change.path == tab.relative) {
                continue;
            }
            let _ = tab.reload(&root.join(&tab.relative));
        }
    }

    /// Run a slow git step off the UI thread. Only one runs at a time, so two clicks never overlap.
    pub(super) fn spawn_work_job(
        &mut self,
        ctx: &Context,
        job: impl FnOnce() -> WorkJob + Send + 'static,
    ) -> bool {
        if self.work_job.is_some() {
            self.status = t!("agent.git_busy").into_owned();
            return false;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(job());
            ctx.request_repaint();
        });
        self.work_job = Some(receiver);
        true
    }

    /// Apply the result of the git step started by `spawn_work_job`.
    pub(super) fn poll_work_job(&mut self, ctx: &Context) {
        use std::sync::mpsc::TryRecvError;
        let Some(received) = self
            .work_job
            .as_ref()
            .map(std::sync::mpsc::Receiver::try_recv)
        else {
            return;
        };
        let reply = match received {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.work_job = None;
                return;
            }
        };
        self.work_job = None;
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
        match reply {
            WorkJob::Snapshot { result, start } => self.finish_snapshot(result, *start, ctx),
            WorkJob::Diff(Ok(diff)) => {
                self.git.set_diff(diff);
                self.show_tool(tools::Tool::Diff);
            }
            WorkJob::Diff(Err(error)) => self.status = error,
            WorkJob::Undo { work, result } => match (result, root) {
                (Ok(()), Some(root)) => {
                    self.status = crate::i18n::plural("agent.undone", work.changes.len());
                    self.reload_clean_tabs(&root, &work.changes);
                    self.git.wanted = true;
                }
                (Err(error), _) => {
                    self.status = t!("agent.undo_failed", error = error).into_owned();
                    self.work = Some(work);
                }
                (Ok(()), None) => {}
            },
            WorkJob::Hunk {
                index,
                hunk,
                result,
            } => self.finish_revert_hunk(index, hunk, result, root.as_deref()),
            WorkJob::Review {
                before,
                result,
                annotate,
            } => self.finish_review(before, result, annotate, ctx),
        }
    }

    pub(super) fn show_work_diff(&mut self, ctx: &Context) {
        let (Some(work), Some(root)) = (
            &self.work,
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        let before = work.before.clone();
        self.spawn_work_job(ctx, move || {
            WorkJob::Diff(
                git::snapshot(&root).and_then(|after| git::snapshot_diff(&root, &before, &after)),
            )
        });
    }

    pub(super) fn undo_work(&mut self, ctx: &Context) {
        if self.work_job.is_some() {
            self.status = t!("agent.git_busy").into_owned();
            return;
        }
        let (Some(work), Some(root)) = (
            self.work.take(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.dirty() && work.changes.iter().any(|c| c.path == tab.relative))
        {
            self.status =
                t!("agent.unsaved_before_undo", file = tab.relative.display()).into_owned();
            self.work = Some(work);
            return;
        }
        self.spawn_work_job(ctx, move || {
            let result = git::restore_snapshot(&root, &work.before, &work.changes);
            WorkJob::Undo { work, result }
        });
    }

    pub(super) fn work_card(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        let Some(work) = &self.work else {
            return;
        };
        let mut action = None;
        Frame::new()
            .fill(pal().card)
            .corner_radius(10.0)
            .stroke(Stroke::new(1.0_f32, pal().accent))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                action = work_summary(ui, work);
            });
        ui.add_space(10.0);
        match action {
            Some(WorkAction::Keep) => self.work = None,
            Some(WorkAction::Diff) => self.show_work_diff(ctx),
            Some(WorkAction::Review) => self.show_tool(tools::Tool::Hunks),
            Some(WorkAction::Undo) => self.undo_work(ctx),
            None => {}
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
        let range = ui::editor::editor_selection(ctx, id, &tab.view.folds)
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

enum WorkAction {
    Keep,
    Diff,
    Review,
    Undo,
}

/// The files the agent changed, what the guard found in them, and what to do next.
fn work_summary(ui: &mut Ui, work: &Work) -> Option<WorkAction> {
    if let Some(error) = &work.error {
        ui.label(RichText::new(error).color(pal().error));
    }
    if work.changes.is_empty() {
        ui.label(RichText::new(t!("agent.work.no_changes")).color(pal().muted));
        return ui
            .add(crate::theme::compact("OK"))
            .clicked()
            .then_some(WorkAction::Keep);
    }
    ui.label(RichText::new(crate::i18n::plural("agent.work.title", work.changes.len())).strong());
    for change in work.changes.iter().take(12) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(change.mark.to_string())
                    .monospace()
                    .color(git::mark_color(change.mark)),
            );
            ui.label(RichText::new(change.path.display().to_string()).monospace());
        });
    }
    if work.changes.len() > 12 {
        ui.label(
            RichText::new(t!("agent.work.more", n = work.changes.len() - 12)).color(pal().muted),
        );
    }
    if !work.findings.is_empty() {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(
            RichText::new(t!("agent.work.guard", n = work.findings.len())).color(pal().amber),
        )
        .id_salt("work-guard")
        .default_open(true)
        .show(ui, |ui| guard::list(ui, &work.findings));
    }
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if !work.hunks.is_empty()
            && ui
                .button(t!("agent.work.review_hunks", n = work.hunks.len()))
                .on_hover_text(t!("agent.work.review_hunks.tooltip"))
                .clicked()
        {
            action = Some(WorkAction::Review);
        }
        if ui.button(t!("agent.work.show_diff")).clicked() {
            action = Some(WorkAction::Diff);
        }
        if ui
            .button(RichText::new(t!("agent.work.keep")).color(pal().green))
            .on_hover_text(t!("agent.work.keep.tooltip"))
            .clicked()
        {
            action = Some(WorkAction::Keep);
        }
        if ui
            .button(RichText::new(t!("agent.work.undo_all")).color(pal().error))
            .on_hover_text(t!("agent.work.undo_all.tooltip"))
            .clicked()
        {
            action = Some(WorkAction::Undo);
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io;
    use std::time::{Duration, Instant};

    #[test]
    fn the_snapshot_is_taken_off_the_ui_thread_and_a_failure_returns_the_message() -> io::Result<()>
    {
        // Not a git repository, so the snapshot fails.
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(dir.path(), &ctx);
        app.agent_mode = Mode::Execute;
        app.prompt = "Change something".into();
        app.send_agent(&ctx);
        // `send_agent` came back with the snapshot still running: nothing waited for it.
        assert!(app.work_job.is_some());
        assert_eq!(app.prompt, "");
        assert!(app.agent_turns.is_empty());
        let deadline = Instant::now() + Duration::from_secs(30);
        while app.work_job.is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            app.poll_work_job(&ctx);
        }
        assert!(app.work_job.is_none());
        assert_eq!(app.prompt, "Change something");
        assert!(app.agent_turns.is_empty());
        assert!(app.work_before.is_none());
        assert_ne!(app.status, "");
        Ok(())
    }

    #[test]
    fn a_message_sent_while_the_snapshot_runs_waits_in_the_queue() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(dir.path(), &ctx);
        app.agent_mode = Mode::Execute;
        app.prompt = "First".into();
        app.send_agent(&ctx);
        app.agent_mode = Mode::Ask;
        app.prompt = "Second".into();
        app.send_agent(&ctx);
        assert_eq!(app.agent_queue.len(), 1);
        assert!(app.agent_turns.is_empty());
        Ok(())
    }

    #[test]
    fn project_settings_load_only_when_trusted() {
        let mut trust = trust::Project::default();
        assert_eq!(setting_sources(&trust), "user");
        trust.claude_settings = true;
        assert_eq!(setting_sources(&trust), "user,project,local");
    }

    #[test]
    fn guarded_files_always_ask() -> Result<(), serde_json::Error> {
        let settings: Value = serde_json::from_str(&settings())?;
        assert_eq!(settings["disableAllHooks"], true);
        let ask = settings["permissions"]["ask"].to_string();
        for path in [".neruvik/**", ".claude/**", ".git/**", ".mcp.json"] {
            assert!(ask.contains(path), "{path} missing from {ask}");
        }
        Ok(())
    }

    #[test]
    fn execute_does_not_allow_remote_packages_or_inline_php() {
        let rules = allowed(Access::Execute, &[]);
        assert!(rules.contains("Bash(cargo:*)"));
        assert!(!rules.contains("Bash(npx:*)"));
        assert!(!rules.contains("Bash(php:*)"));
    }

    fn turn(session: u32, prompt: &str, answer: &str, ok: bool) -> AgentTurn {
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
    fn conversation_keeps_successful_turns_of_the_session() {
        let turns = [
            turn(0, "old", "a0", true),
            turn(1, "first", "a1", true),
            turn(1, "failed", "x", false),
            turn(1, "second", "a2", true),
        ];
        let text = conversation(&turns, 1, "Codex");
        assert!(text.contains("User: first\nAgent: a1"), "{text}");
        assert!(text.contains("User: second"), "{text}");
        assert!(!text.contains("old") && !text.contains("failed"), "{text}");
        assert!(text.ends_with("New message:\n"));
        assert_eq!(conversation(&turns, 2, "Codex"), "");
    }

    #[test]
    fn resumed_sessions_skip_the_pasted_history() {
        let mut first = turn(1, "first", "a1", true);
        first.thread = Some("s-1".into());
        let turns = [first];
        assert_eq!(conversation(&turns, 1, "Claude Code"), "");
        assert!(conversation(&turns, 1, "Codex").contains("first"));
    }

    #[test]
    fn claude_stream_becomes_steps_answer_and_session() {
        let root = Path::new("/p");
        let mut answer = turn(0, "q", "", true);
        let stream = concat!(
            r#"{"type":"system","subtype":"init","session_id":"abc"}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Czytam."},{"type":"tool_use","name":"Read","input":{"file_path":"/p/src/a.rs"}}]}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo test"}}]}}"#,
            "\n",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Gotowe.","session_id":"abc"}"#,
        );
        // Split mid-line, the way pipes deliver output.
        let (a, b) = stream.split_at(60);
        feed(&mut answer, root, a);
        assert!(answer.steps.is_empty(), "{:?}", answer.steps);
        feed(&mut answer, root, b);
        assert_eq!(answer.answer, "Czytam.");
        finish_feed(&mut answer, root);
        assert_eq!(answer.steps, ["Reading src/a.rs", "Running: cargo test"]);
        assert_eq!(answer.answer, "Gotowe.");
        assert_eq!(answer.thread.as_deref(), Some("abc"));
    }

    #[test]
    fn codex_events_and_plain_errors() {
        let root = Path::new("/p");
        let mut answer = turn(0, "q", "", true);
        feed(
            &mut answer,
            root,
            concat!(
                r#"{"type":"thread.started","thread_id":"t-9"}"#,
                "\n",
                r#"{"type":"item.started","item":{"type":"command_execution","command":"cargo build"}}"#,
                "\n",
                r#"{"type":"item.completed","item":{"type":"command_execution","command":"cargo build","exit_code":101}}"#,
                "\n",
                r#"{"type":"item.completed","item":{"type":"file_change","changes":[{"path":"/p/src/b.rs","kind":"update"}]}}"#,
                "\n",
                r#"{"type":"item.completed","item":{"type":"agent_message","text":"Poprawione."}}"#,
                "\nNot logged in\n",
            ),
        );
        assert_eq!(answer.thread.as_deref(), Some("t-9"));
        assert_eq!(
            answer.steps,
            [
                "Running: cargo build",
                "  exit code 101",
                "Changing src/b.rs"
            ]
        );
        assert_eq!(answer.answer, "Poprawione.\nNot logged in");
    }

    #[test]
    fn context_lists_files_and_the_output_tail() {
        let chips = [Chip::File("src/a.rs".into()), Chip::Output];
        let text = context(&chips, "error[E0425]");
        assert!(
            text.contains("src/a.rs") && text.contains("error[E0425]"),
            "{text}"
        );
        assert!(!context(&[Chip::Output], "  ").contains("wynik"));
    }

    #[test]
    fn the_installed_engine_is_the_default() {
        assert_eq!(choose_with("", |_| true), Ok(Engine::Claude));
        assert_eq!(
            choose_with("", |engine| engine == Engine::Codex),
            Ok(Engine::Codex)
        );
        assert_eq!(choose_with("codex", |_| true), Ok(Engine::Codex));
        assert!(choose_with("claude", |engine| engine == Engine::Codex).is_err());
        assert!(choose_with("", |_| false).is_err());
    }

    #[test]
    fn json_is_found_inside_a_chatty_answer() {
        let answer = "Oto plan:\n```json\n[\"Dodaj model\", \"Dodaj test\"]\n```\nGotowe.";
        assert_eq!(
            extract_json::<Vec<String>>(answer).unwrap(),
            ["Dodaj model", "Dodaj test"]
        );
        let map = "Mapa {nie json} {\"summary\": \"Sklep\", \"modules\": [{\"name\": \"api\", \"path\": \"src/api\"}]}";
        let parsed: map::ProjectMap = extract_json(map).unwrap();
        assert_eq!(parsed.modules[0].path, "src/api");
        assert!(extract_json::<Vec<Place>>("brak danych").is_err());
    }

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta (claude lub codex)"]
    fn execute_mode_edits_builds_resumes_and_undoes_with_the_installed_agent() -> io::Result<()> {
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
        fs::write(root.join("Makefile"), "test:\n\tpython3 -m unittest -q\n")?;
        fs::write(root.join(".gitignore"), "__pycache__/\n")?;
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=K", "-c", "user.email=k@example.invalid"])
                .args(args)
                .current_dir(root)
                .output()
                .map(drop)
        };
        git(&["init", "-q"])?;
        git(&["add", "."])?;
        git(&["commit", "-q", "-m", "init"])?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        let wait = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(300);
            while (app.agent_job.is_some() || app.work_job.is_some()) && Instant::now() < deadline {
                app.poll(&ctx);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        app.agent_mode = Mode::Execute;
        app.prompt =
            "Test w test_calc.py nie przechodzi. Popraw calc.py i sprawdź poleceniem make test."
                .into();
        app.send_agent(&ctx);
        wait(&mut app);
        // The hunk notes run as a turn of their own after the work.
        let turn = app
            .agent_turns
            .iter()
            .rev()
            .find(|turn| turn.purpose == Purpose::Execute)
            .unwrap();
        println!("{:?}\n{}\n{:?}", turn.steps, turn.answer, turn.result);
        assert!(turn.thread.is_some());
        assert!(turn.steps.iter().any(|step| step.contains("calc.py")));
        assert!(turn.steps.iter().any(|step| step.contains("make test")));
        assert!(!turn.answer.contains("odrzu"), "{}", turn.answer);
        let work = app.work.as_ref().expect("work to review");
        assert_eq!(
            work.changes
                .iter()
                .map(|c| c.path.clone())
                .collect::<Vec<_>>(),
            [PathBuf::from("calc.py")]
        );
        assert!(fs::read_to_string(root.join("calc.py"))?.contains("100"));

        app.agent_mode = Mode::Ask;
        app.prompt = "Który plik przed chwilą zmieniłeś? Odpowiedz samą nazwą pliku.".into();
        app.send_agent(&ctx);
        wait(&mut app);
        let first = app.agent_turns[0].thread.clone();
        let turn = app.agent_turns.last().unwrap();
        println!("{}\n{:?}", turn.answer, turn.result);
        assert!(turn.answer.contains("calc.py"), "{}", turn.answer);
        assert_eq!(turn.thread, first);

        app.undo_work(&ctx);
        while app.work_job.is_some() {
            std::thread::sleep(Duration::from_millis(20));
            app.poll_work_job(&ctx);
        }
        assert!(app.work.is_none());
        assert!(fs::read_to_string(root.join("calc.py"))?.contains("total - percent"));
        Ok(())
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

    #[test]
    fn fix_prompt_keeps_the_end_of_long_output() {
        let config = RunConfig {
            name: "Testy".into(),
            program: "cargo".into(),
            args: "test".into(),
            ..RunConfig::default()
        };
        let output = format!("{}KONIEC błędu", "x".repeat(20_000));
        let prompt = fix_prompt(&config, &output, Some("Dodaj rabat"));
        assert!(prompt.contains("`cargo test`"));
        assert!(prompt.contains("KONIEC błędu"));
        assert!(prompt.contains("Dodaj rabat"));
        assert!(prompt.len() < 8000);
    }
}
