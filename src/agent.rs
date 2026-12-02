use super::{
    byte_at, chrome, fs, git, guard, hunks, language, name, pal, proposal, read_text, runs, specs,
    tools, ui, usage, workspace, AgentTurn, App, Context, Dock, Frame, Location, Path, PathBuf,
    Range, RichText, RunConfig, Sidebar, Stream, Stroke, Ui, Value,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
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

    pub fn install_hint(self) -> &'static str {
        match self {
            Self::Claude => "Instalacja: claude.ai/install (natywny instalator), potem „claude” i /login w terminalu",
            Self::Codex => "Instalacja: npm install -g @openai/codex, potem „codex login” w terminalu",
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
    pub(super) fn agent_picker(&mut self, ui: &mut Ui) {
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
        chrome::picker(ui, "agent-engine", 150.0, &current, None, |ui| {
            if ui
                .selectable_label(preference.trim().is_empty(), "Automatycznie")
                .on_hover_text("Pierwszy zainstalowany: Claude Code, potem Codex")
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
                    format!("{} · nie zainstalowano", engine.name())
                };
                let response = ui
                    .add_enabled(
                        installed,
                        egui::SelectableLabel::new(preference.trim() == engine.program(), label),
                    )
                    .on_disabled_hover_text(engine.install_hint());
                if response.clicked() {
                    chosen = Some(engine.program().to_owned());
                }
            }
        })
        .on_hover_text("Agent AI używany przez Kern");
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
        match workspace::write_json(&workspace.root().join(".kern/config.json"), &settings) {
            Ok(()) => {
                workspace.settings = settings;
                self.status = if budget > 0.0 {
                    format!("Dzienny limit agenta: {}", usage::dollars(budget))
                } else {
                    "Agent bez dziennego limitu".into()
                };
            }
            Err(error) => self.status = format!("Zapis konfiguracji: {error}"),
        }
    }

    fn set_agent(&mut self, value: String) {
        let Some(workspace) = self.workspace.as_mut() else {
            return;
        };
        let mut settings = workspace.settings.clone();
        settings.agent = value;
        match workspace::write_json(&workspace.root().join(".kern/config.json"), &settings) {
            Ok(()) => {
                self.engine_label = choose(&settings.agent)
                    .map_or_else(|_| "Brak agenta".into(), |engine| engine.name().into());
                workspace.settings = settings;
                self.status = format!("Agent: {}", self.engine_label);
            }
            Err(error) => self.status = format!("Zapis konfiguracji: {error}"),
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
            format!(
                "Nie znaleziono programu {} ({}). Zainstaluj go albo zmień \"agent\" w .kern/config.json.",
                engine.program(),
                engine.name()
            )
        }),
        None => pick(Engine::Claude)
            .or_else(|| pick(Engine::Codex))
            .ok_or_else(|| {
                "Nie znaleziono agenta. Zainstaluj Claude Code (claude) albo Codex (codex).".into()
            }),
    }
}

/// Build commands the agent may run in the Execute mode.
pub const COMMANDS: &[&str] = &[
    "cargo",
    "make",
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "bun",
    "go",
    "composer",
    "php",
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

fn command(engine: Engine, access: Access, root: &Path, resume: Option<&str>) -> Command {
    let mut command = workspace::tool(engine.program());
    match engine {
        Engine::Claude => {
            let tools = match access {
                Access::Read => "Read,Grep,Glob".to_owned(),
                Access::Edit => "Read,Grep,Glob,Edit,Write".to_owned(),
                Access::Execute => "Read,Grep,Glob,Edit,Write,Bash".to_owned(),
            };
            let allowed = match access {
                Access::Execute => {
                    let commands: Vec<String> = COMMANDS
                        .iter()
                        .map(|program| format!("Bash({program}:*)"))
                        .collect();
                    format!("Read,Grep,Glob,Edit,Write,{}", commands.join(","))
                }
                _ => tools.clone(),
            };
            command.args([
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--strict-mcp-config",
                "--permission-mode",
                "dontAsk",
                "--tools",
                &tools,
                "--allowedTools",
                &allowed,
            ]);
            if access == Access::Execute {
                // User-level hooks may rewrite commands (e.g. prefix them with a wrapper),
                // so they would no longer match the allowed build commands above.
                command.args(["--setting-sources", "project,local"]);
            }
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
        "Read" => format!("Czyta {}", path()),
        "Edit" | "MultiEdit" => format!("Zmienia {}", path()),
        "Write" => format!("Zapisuje {}", path()),
        "Grep" => format!("Szuka „{}”", text("pattern")),
        "Glob" => format!("Szuka plików {}", text("pattern")),
        "Bash" => format!("Uruchamia: {}", text("command")),
        "TodoWrite" => "Aktualizuje listę kroków".into(),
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
        "result" => {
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
                Some("command_execution") if !done => turn.steps.push(format!(
                    "Uruchamia: {}",
                    item["command"].as_str().unwrap_or_default()
                )),
                Some("command_execution") => {
                    if let Some(code) = item["exit_code"].as_i64().filter(|code| *code != 0) {
                        turn.steps.push(format!("  kod wyjścia {code}"));
                    }
                }
                Some("file_change") if done => {
                    for change in item["changes"].as_array().into_iter().flatten() {
                        turn.steps.push(format!(
                            "Zmienia {}",
                            short_path(root, change["path"].as_str().unwrap_or_default())
                        ));
                    }
                }
                _ => {}
            }
        }
        "turn.failed" | "error" => {
            let message = value["error"]["message"]
                .as_str()
                .or_else(|| value["message"].as_str())
                .unwrap_or("Błąd agenta");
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
    let mut last = String::from("Agent nie zwrócił danych w formacie JSON.");
    for (start, _) in text.match_indices(['{', '[']) {
        match serde_json::Deserializer::from_str(&text[start..])
            .into_iter::<T>()
            .next()
        {
            Some(Ok(value)) => return Ok(value),
            Some(Err(error)) => last = format!("Nie udało się odczytać odpowiedzi agenta: {error}"),
            None => {}
        }
    }
    Err(last)
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Mode {
    #[default]
    Ask,
    Plan,
    Propose,
    Execute,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Ask, Self::Plan, Self::Propose, Self::Execute];

    pub fn title(self) -> &'static str {
        match self {
            Self::Ask => "Zapytaj",
            Self::Plan => "Zaplanuj",
            Self::Propose => "Zaproponuj zmianę",
            Self::Execute => "Wykonaj",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Ask => "Zapytaj o kod…",
            Self::Plan => "Opisz, co chcesz zrobić, a agent rozpisze kroki…",
            Self::Propose => "Opisz zmianę; zobaczysz diff przed zapisem…",
            Self::Execute => "Opisz zadanie; agent zmieni pliki i uruchomi build i testy…",
        }
    }

    pub fn footer(self) -> &'static str {
        match self {
            Self::Ask | Self::Plan => "tylko do odczytu",
            Self::Propose => "pliki zmienią się po akceptacji",
            Self::Execute => "zmienia pliki i uruchamia build; zmiany można cofnąć",
        }
    }
}

pub fn execute_prompt(request: &str) -> String {
    format!(
        "{request}\n\nWprowadź zmiany bezpośrednio w plikach projektu. Możesz uruchamiać polecenia budowania i testów \
(np. cargo build, cargo test, cargo clippy, make, npm test), żeby sprawdzić swoją pracę; inne polecenia są zablokowane. \
Nie twórz commitów, nie wypychaj zmian i nie ruszaj katalogu .kern. Na końcu w kilku zdaniach po polsku napisz, \
co zmieniłeś i jak to sprawdziłeś."
    )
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
                    .as_deref()
                    .is_some_and(|status| status.ends_with(": 0"))
        })
        .collect();
    let past = &past[past.len().saturating_sub(HISTORY_TURNS)..];
    if past.is_empty() {
        return String::new();
    }
    let mut text = String::from("Wcześniejsza rozmowa w tej sesji:\n");
    for turn in past {
        text.push_str(&format!(
            "\nUżytkownik: {}\nAgent: {}\n",
            turn.prompt.trim(),
            tail(turn.answer.trim(), HISTORY_ANSWER)
        ));
    }
    text.push_str("\nNowa wiadomość:\n");
    text
}

pub fn context(chips: &[Chip], output: &str) -> String {
    let mut text = String::new();
    for chip in chips {
        match chip {
            Chip::File(path) => text.push_str(&format!(
                "\n\nPlik w kontekście: {} (przeczytaj go, jeśli trzeba).",
                path.display()
            )),
            Chip::Output if !output.trim().is_empty() => text.push_str(&format!(
                "\n\nOstatni wynik uruchomienia:\n```\n{}\n```",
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

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ProjectMap {
    pub summary: String,
    pub modules: Vec<Module>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Module {
    pub name: String,
    pub path: String,
    pub summary: String,
    pub depends: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Place {
    pub path: String,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub reason: String,
}

#[derive(Default)]
pub struct Views {
    pub map_open: bool,
    pub map: Option<ProjectMap>,
    pub map_error: Option<String>,
    pub meaning: Option<(String, Vec<Place>)>,
    pub meaning_error: Option<String>,
    pub explain_open: bool,
    pub failed_run: Option<String>,
}

fn map_path(root: &Path) -> PathBuf {
    root.join(".kern/map.json")
}

const MAP_PROMPT: &str = "Przejrzyj ten projekt i opisz jego architekturę dla osoby, która widzi go pierwszy raz. \
Odpowiedz wyłącznie obiektem JSON w tej postaci: \
{\"summary\": \"2–4 zdania: co robi projekt i jak jest zbudowany\", \
\"modules\": [{\"name\": \"nazwa modułu\", \"path\": \"ścieżka względna do pliku lub katalogu\", \
\"summary\": \"1–2 zdania, za co odpowiada\", \"depends\": [\"nazwy innych modułów z tej listy, z których korzysta\"]}]}. \
Podaj 4–15 najważniejszych modułów, w kolejności od punktu wejścia. Pomiń katalog .kern (to dane edytora). Pisz po polsku.";

fn meaning_prompt(query: &str) -> String {
    format!(
        "Znajdź w tym projekcie miejsca w kodzie związane z: „{query}”. Szukaj po znaczeniu, nie tylko po słowach. \
Odpowiedz wyłącznie tablicą JSON, najwyżej 15 elementów, najtrafniejsze pierwsze: \
[{{\"path\": \"ścieżka względna\", \"line\": numer wiersza od 1, \"reason\": \"krótko po polsku, dlaczego to miejsce pasuje\"}}]. \
Pomiń katalog .kern (to dane edytora). Jeśli nic nie pasuje, zwróć []."
    )
}

fn fix_prompt(config: &RunConfig, output: &str, task: Option<&str>) -> String {
    let command = format!("{} {}", config.program.trim(), config.args.trim());
    let goal = task.map_or_else(String::new, |task| {
        format!("\nPracujesz nad zadaniem: {task}\n")
    });
    format!(
        "Konfiguracja uruchomienia „{}” (`{}`) kończy się błędem. Popraw kod projektu tak, aby przechodziła.{goal}\n\
Zmieniaj testy lub konfigurację tylko wtedy, gdy są ewidentnie błędne. Nie uruchamiaj poleceń: Kern uruchomi konfigurację ponownie po Twoich zmianach. \
Na końcu w 1–3 zdaniach napisz, co poprawiłeś.\n\nKoniec ostatniego wyniku:\n```\n{}\n```",
        config.name,
        command.trim(),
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
            self.status = "Agent jest zajęty. Poczekaj na koniec bieżącego zadania.".into();
            return false;
        }
        let engine = match choose(&workspace.settings.agent) {
            Ok(engine) => engine,
            Err(error) => {
                self.status.clone_from(&error);
                return false;
            }
        };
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
        });
        let command = command(engine, access, workspace.root(), resume.as_deref());
        self.agent_job = Some(workspace::ask(command, request, ctx));
        true
    }

    pub(super) fn agent_finished(&mut self, ctx: &Context) {
        let Some(turn) = self.agent_turns.last() else {
            return;
        };
        let success = turn
            .result
            .as_deref()
            .is_some_and(|status| status.ends_with(": 0"));
        let purpose = turn.purpose.clone();
        let answer = turn.answer.clone();
        match purpose {
            Purpose::Execute => {
                self.review_work();
                self.note_work(ctx);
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
                            turn.result = Some(error);
                        }
                    }
                    None => {}
                }
            }
            Purpose::Map if success => match extract_json::<ProjectMap>(&answer) {
                Ok(map) => {
                    if let Some(workspace) = &self.workspace {
                        if let Err(error) = workspace::write_json(&map_path(workspace.root()), &map)
                        {
                            self.status = format!("Zapis mapy: {error}");
                        }
                    }
                    self.views.map = Some(map);
                    self.views.map_error = None;
                    self.views.map_open = true;
                }
                Err(error) => self.views.map_error = Some(error),
            },
            Purpose::Meaning(query) if success => match extract_json::<Vec<Place>>(&answer) {
                Ok(places) => {
                    self.views.meaning = Some((query, places));
                    self.views.meaning_error = None;
                }
                Err(error) => self.views.meaning_error = Some(error),
            },
            Purpose::Plan(spec) if success => match extract_json::<Vec<String>>(&answer) {
                Ok(tasks) if !tasks.is_empty() => self.add_spec_tasks(&spec, &tasks),
                Ok(_) => self.status = "Agent nie zaproponował zadań.".into(),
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
                    self.status = "Agent zakończył się błędem. Szczegóły w panelu Agenta.".into();
                }
            }
        }
    }

    /// Start the Execute mode: snapshot the project, then let the agent edit and build.
    pub(super) fn start_work(&mut self, label: String, request: &str, ctx: &Context) -> bool {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return false;
        };
        if let Some(tab) = self.tabs.iter().find(|tab| tab.dirty()) {
            self.status = format!(
                "Zapisz {} przed trybem Wykonaj, żeby agent pracował na aktualnych plikach.",
                tab.relative.display()
            );
            return false;
        }
        if self
            .work
            .as_ref()
            .is_some_and(|work| !work.changes.is_empty())
        {
            self.status = "Najpierw zachowaj albo cofnij poprzednie zmiany agenta.".into();
            return false;
        }
        let before = match git::snapshot(&root) {
            Ok(tree) => tree,
            Err(error) => {
                self.status = format!(
                    "Tryb Wykonaj wymaga repozytorium Git, żeby pokazać i cofnąć zmiany: {error}"
                );
                return false;
            }
        };
        self.work = None;
        self.work_before = Some(before);
        if self.start_agent(
            label,
            execute_prompt(request),
            Access::Execute,
            Purpose::Execute,
            ctx,
        ) {
            true
        } else {
            self.work_before = None;
            false
        }
    }

    /// Compare the project with the snapshot taken before the agent started.
    pub(super) fn review_work(&mut self) {
        let (Some(before), Some(root)) = (
            self.work_before.take(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        let result = git::snapshot(&root).and_then(|after| {
            Ok((
                git::snapshot_changes(&root, &before, &after)?,
                git::snapshot_patch(&root, &before, &after)?,
            ))
        });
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
    }

    pub(super) fn reload_clean_tabs(&mut self, root: &Path, changes: &[git::Change]) {
        for tab in &mut self.tabs {
            if tab.dirty() || !changes.iter().any(|change| change.path == tab.relative) {
                continue;
            }
            if let Ok((text, crlf)) = read_text(&root.join(&tab.relative)) {
                tab.text.clone_from(&text);
                tab.saved = text;
                tab.crlf = crlf;
                tab.changes += 1;
                tab.highlight = None;
            }
        }
    }

    pub(super) fn show_work_diff(&mut self) {
        let (Some(work), Some(root)) = (
            &self.work,
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) else {
            return;
        };
        let diff =
            git::snapshot(&root).and_then(|after| git::snapshot_diff(&root, &work.before, &after));
        match diff {
            Ok(diff) => {
                self.git.diff = Some(diff);
                self.show_tool(tools::Tool::Diff);
            }
            Err(error) => self.status = error,
        }
    }

    pub(super) fn undo_work(&mut self) {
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
            self.status = format!(
                "{} ma niezapisane zmiany. Zapisz albo odrzuć je przed cofnięciem.",
                tab.relative.display()
            );
            self.work = Some(work);
            return;
        }
        match git::restore_snapshot(&root, &work.before, &work.changes) {
            Ok(()) => {
                self.status = format!("Cofnięto zmiany agenta ({} plików).", work.changes.len());
                self.reload_clean_tabs(&root, &work.changes);
                self.git.wanted = true;
            }
            Err(error) => {
                self.status = format!("Cofanie: {error}");
                self.work = Some(work);
            }
        }
    }

    pub(super) fn work_card(&mut self, ui: &mut Ui) {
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
            Some(WorkAction::Diff) => self.show_work_diff(),
            Some(WorkAction::Review) => self.show_tool(tools::Tool::Hunks),
            Some(WorkAction::Undo) => self.undo_work(),
            None => {}
        }
    }

    fn launch_for_fix(&mut self, config: &RunConfig, ctx: &Context) {
        if self.execution.active.is_some() {
            self.status = "Zatrzymaj bieżące uruchomienie przed naprawą.".into();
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
        let label = format!(
            "Napraw „{}” · próba {}/{ATTEMPTS}",
            fix.config.name, fix.attempt
        );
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

    pub(super) fn run_finished(&mut self, result: &str, ctx: &Context) {
        let success = result.ends_with(": 0");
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
                format!("„{name}” przechodzi.")
            } else {
                format!("„{name}” przechodzi po poprawkach agenta ({attempts}).")
            };
            if let Some(task) = task {
                self.mark_spec_task(&task, true);
            }
        } else if attempts >= ATTEMPTS {
            self.fix = None;
            self.views.failed_run = Some(name.clone());
            self.status = format!(
                "Agent nie naprawił „{name}” w {ATTEMPTS} próbach. Zobacz Wynik i panel Agenta."
            );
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
            self.status = "Brak konfiguracji uruchomienia do naprawy.".into();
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
                    format!("Kern uruchamia „{}”", fix.config.name)
                } else {
                    format!("Agent poprawia kod · próba {}/{ATTEMPTS}", fix.attempt)
                };
                ui.label(RichText::new(text).color(pal().accent));
                stop = ui.button("Przerwij naprawę").clicked();
            });
        } else if let Some(name) = &self.views.failed_run {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("„{name}” zakończyło się błędem.")).color(pal().amber),
                );
                start = ui
                    .add_enabled(
                        self.agent_job.is_none(),
                        egui::Button::new("Napraw z agentem"),
                    )
                    .on_hover_text("Agent poprawia kod, a Kern uruchamia ponownie, do 3 prób")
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
                turn.result = Some("Przerwano.".into());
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
        for (uri, diagnostics) in &self.diagnostics {
            let path = uri
                .to_file_path()
                .ok()
                .and_then(|path| {
                    path.strip_prefix(workspace.root())
                        .ok()
                        .map(Path::to_path_buf)
                })
                .unwrap_or_else(|| PathBuf::from(uri.path()));
            for diagnostic in diagnostics {
                if diagnostic["severity"]
                    .as_u64()
                    .is_some_and(|severity| severity > 1)
                {
                    continue;
                }
                lines.push(format!(
                    "{}:{}: {}",
                    path.display(),
                    diagnostic["range"]["start"]["line"].as_u64().unwrap_or(0) + 1,
                    diagnostic["message"].as_str().unwrap_or_default()
                ));
            }
        }
        if lines.is_empty() {
            self.status = "Brak błędów do naprawienia.".into();
            return;
        }
        lines.truncate(30);
        let request = format!(
            "Serwery językowe zgłaszają w projekcie te błędy. Popraw kod tak, aby zniknęły, bez zmiany zamierzonego działania. \
Nie uruchamiaj poleceń. Na końcu w 1–3 zdaniach napisz, co poprawiłeś.\n\n{}",
            lines.join("\n")
        );
        let label = format!("Napraw problemy ({})", lines.len());
        self.start_agent(label, request, Access::Edit, Purpose::Fix, ctx);
    }

    pub(super) fn explain_selection(&mut self, index: usize, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let id = ui::editor::editor_id(Some(workspace.root()), &tab.relative);
        let range = egui::TextEdit::load_state(ctx, id)
            .and_then(|state| state.cursor.char_range())
            .filter(|range| range.primary.index != range.secondary.index)
            .map(|range| range.sorted());
        let (code, first, label) = match range {
            Some([start, end]) => {
                let code =
                    &tab.text[byte_at(&tab.text, start.index)..byte_at(&tab.text, end.index)];
                let first = language::position(&tab.text, start.index).line + 1;
                (code, first, "zaznaczenie")
            }
            None => (tab.text.as_str(), 1, "plik"),
        };
        let code: String = code.chars().take(CODE_LIMIT).collect();
        let last = first + code.bytes().filter(|byte| *byte == b'\n').count();
        let path = tab.relative.display().to_string();
        let request = format!(
            "Wyjaśnij po polsku, co robi ten kod i jak pasuje do reszty projektu. Zwięźle: najpierw jedno zdanie podsumowania, \
potem najważniejsze szczegóły i ewentualne pułapki. Możesz zajrzeć do innych plików projektu.\n\n{path} (wiersze {first}–{last}):\n```\n{code}\n```"
        );
        let label = format!("Wyjaśnij {label}: {} {first}–{last}", name(&tab.relative));
        if self.start_agent(label, request, Access::Read, Purpose::Explain, ctx) {
            self.views.explain_open = true;
        }
    }

    pub(super) fn open_map(&mut self) {
        if self.views.map.is_none() {
            if let Some(workspace) = &self.workspace {
                self.views.map = fs::read(map_path(workspace.root()))
                    .ok()
                    .and_then(|data| serde_json::from_slice(&data).ok());
            }
        }
        self.views.map_open = true;
    }

    pub(super) fn generate_map(&mut self, ctx: &Context) {
        self.views.map_error = None;
        self.start_agent(
            "Mapa projektu".into(),
            MAP_PROMPT.into(),
            Access::Read,
            Purpose::Map,
            ctx,
        );
    }

    pub(super) fn search_meaning(&mut self, query: String, ctx: &Context) {
        self.views.meaning = Some((query.clone(), Vec::new()));
        self.views.meaning_error = None;
        self.start_agent(
            format!("Szukaj po znaczeniu: {query}"),
            meaning_prompt(&query),
            Access::Read,
            Purpose::Meaning(query),
            ctx,
        );
    }

    fn agent_running(&self, purpose: &Purpose) -> bool {
        self.agent_job.is_some()
            && self
                .agent_turns
                .last()
                .is_some_and(|turn| &turn.purpose == purpose)
    }

    fn open_place(&mut self, path: &str, line: u32) {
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

    fn map_window(&mut self, ctx: &Context) {
        if !self.views.map_open {
            return;
        }
        let mut open = true;
        let mut generate = false;
        let mut target = None;
        let busy = self.agent_running(&Purpose::Map);
        egui::Window::new("Mapa projektu")
            .id(egui::Id::new("project-map"))
            .open(&mut open)
            .default_size([620.0, 560.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let label = if self.views.map.is_some() {
                        "Odśwież mapę"
                    } else {
                        "Wygeneruj mapę"
                    };
                    generate = ui
                        .add_enabled(self.agent_job.is_none(), egui::Button::new(label))
                        .on_hover_text("Agent przegląda projekt (tylko odczyt)")
                        .clicked();
                    if busy {
                        ui.spinner();
                        ui.label(RichText::new("Agent przegląda projekt…").color(pal().muted));
                    }
                });
                if let Some(error) = &self.views.map_error {
                    ui.label(RichText::new(error).color(pal().error));
                }
                ui.separator();
                let Some(map) = &self.views.map else {
                    ui.label(
                        RichText::new(
                            "Mapy jeszcze nie ma. Agent opisze moduły projektu i zależności między nimi; wynik trafi do .kern/map.json.",
                        )
                        .color(pal().muted),
                    );
                    return;
                };
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&map.summary).size(13.5)).wrap());
                    ui.add_space(10.0);
                    for module in &map.modules {
                        Frame::new()
                            .fill(pal().card)
                            .corner_radius(8.0)
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&module.name).strong());
                                    let link = ui.link(RichText::new(&module.path).monospace().size(11.5));
                                    if link.on_hover_text("Otwórz").clicked() {
                                        target = Some(module.path.clone());
                                    }
                                });
                                ui.add(egui::Label::new(&module.summary).wrap());
                                if !module.depends.is_empty() {
                                    ui.label(
                                        RichText::new(format!(
                                            "korzysta z: {}",
                                            module.depends.join(", ")
                                        ))
                                        .size(11.5)
                                        .color(pal().muted),
                                    );
                                }
                            });
                        ui.add_space(6.0);
                    }
                });
            });
        self.views.map_open = open;
        if generate {
            self.generate_map(ctx);
        }
        if let Some(path) = target {
            self.open_map_target(&path);
        }
    }

    fn open_map_target(&mut self, path: &str) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let full = workspace.root().join(path.trim_matches('/'));
        if full.is_file() {
            self.open_tab(Path::new(path.trim_matches('/')));
        } else {
            self.status = format!("{path} to katalog. Znajdziesz go w drzewie projektu.");
            self.sidebar = Sidebar::Project;
            self.sidebar_open = true;
        }
    }

    fn meaning_window(&mut self, ctx: &Context) {
        let Some((query, places)) = &self.views.meaning else {
            return;
        };
        let mut open = true;
        let mut target = None;
        let busy = self.agent_running(&Purpose::Meaning(query.clone()));
        egui::Window::new(format!("Po znaczeniu: {query}"))
            .id(egui::Id::new("meaning-search"))
            .open(&mut open)
            .default_size([560.0, 420.0])
            .collapsible(false)
            .show(ctx, |ui| {
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Agent szuka w projekcie…").color(pal().muted));
                    });
                } else if let Some(error) = &self.views.meaning_error {
                    ui.label(RichText::new(error).color(pal().error));
                } else if places.is_empty() {
                    ui.label(RichText::new("Nic nie pasuje.").color(pal().muted));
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
        egui::Window::new("Wyjaśnienie")
            .id(egui::Id::new("explain"))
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
                    match turn.result.as_deref() {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(turn.engine).color(pal().muted));
                            });
                        }
                        Some(status) if !status.ends_with(": 0") => {
                            ui.label(RichText::new(status).color(pal().amber));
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
        ui.label(RichText::new("Agent nie zmienił plików.").color(pal().muted));
        return ui.small_button("OK").clicked().then_some(WorkAction::Keep);
    }
    ui.label(RichText::new(format!("Zmiany agenta · {} plików", work.changes.len())).strong());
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
        ui.label(RichText::new(format!("i {} więcej", work.changes.len() - 12)).color(pal().muted));
    }
    if !work.findings.is_empty() {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(
            RichText::new(format!("Strażnik: {} do sprawdzenia", work.findings.len()))
                .color(pal().amber),
        )
        .id_salt("work-guard")
        .default_open(true)
        .show(ui, |ui| guard::list(ui, &work.findings));
    }
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if !work.hunks.is_empty()
            && ui
                .button(format!("Przejrzyj fragmenty ({})", work.hunks.len()))
                .on_hover_text("Każdy fragment z opisem agenta; zostaw albo cofnij pojedynczo")
                .clicked()
        {
            action = Some(WorkAction::Review);
        }
        if ui.button("Pokaż diff").clicked() {
            action = Some(WorkAction::Diff);
        }
        if ui
            .button(RichText::new("Zachowaj").color(pal().green))
            .on_hover_text("Zmiany zostają w plikach; commit zrobisz w panelu Git")
            .clicked()
        {
            action = Some(WorkAction::Keep);
        }
        if ui
            .button(RichText::new("Cofnij wszystko").color(pal().error))
            .on_hover_text("Przywraca pliki sprzed pracy agenta")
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
    use std::io;
    use std::time::{Duration, Instant};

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
            answer: answer.into(),
            result: Some(
                if ok {
                    "Zakończono: 0"
                } else {
                    "Zakończono: 1"
                }
                .into(),
            ),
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
        assert!(text.contains("Użytkownik: first\nAgent: a1"), "{text}");
        assert!(text.contains("Użytkownik: second"), "{text}");
        assert!(!text.contains("old") && !text.contains("failed"), "{text}");
        assert!(text.ends_with("Nowa wiadomość:\n"));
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
        assert_eq!(answer.steps, ["Czyta src/a.rs", "Uruchamia: cargo test"]);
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
                "Uruchamia: cargo build",
                "  kod wyjścia 101",
                "Zmienia src/b.rs"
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
        let parsed: ProjectMap = extract_json(map).unwrap();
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
            while app.agent_job.is_some() && Instant::now() < deadline {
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
        let turn = app.agent_turns.last().unwrap();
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

        app.undo_work();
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
            app.status.contains("przechodzi po poprawkach"),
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
        let spec = PathBuf::from(".kern/specs/vat.md");
        fs::create_dir_all(root.join(".kern/specs"))?;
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
        assert!(!map.modules.is_empty() && root.join(".kern/map.json").is_file());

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
