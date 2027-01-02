use crate::run_targets::Cancel;
use crate::run_targets::process::{self, Program, Stops};
use neruvik_framework::Detected;
use neruvik_plugin_api::targets::Exit;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::cell::RefCell;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub language_servers: BTreeMap<String, Vec<String>>,
    pub environments: BTreeMap<String, BTreeMap<String, String>>,
    pub run_configurations: Vec<RunConfig>,
    /// Detected configurations that the person does not want to see, by [`RunConfig::detected`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_runs: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub run_targets: Vec<crate::run_targets::Saved>,
    pub elasticsearch: BTreeMap<String, crate::elasticsearch::Config>,
    pub databases: BTreeMap<String, Vec<crate::database::Source>>,
    pub agent: String,
    /// Dollars the agent may spend in this project per day; 0 means no limit.
    pub agent_budget: f64,
    /// Background tasks working at once; 0 means the default.
    pub tasks_parallel: usize,
    /// A Debug Adapter Protocol command used instead of the one Neruvik picks.
    pub debug_adapter: Vec<String>,
    /// Adapters of more languages, or other ones for those that Neruvik knows.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub debuggers: Vec<crate::debugger::Adapter>,
    /// Where the debugger waits for programs of others; without it, where its plugin says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_port: Option<u16>,
    /// What a program has in its request to come to this project, such as `XDEBUG_TRIGGER`. Without
    /// it, the key has the name of the project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_key: Option<String>,
    /// The address of the page that is debugged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_url: Option<String>,
    /// The commands of adapters by the ID of the debugger, each in place of `debug_adapter`. An
    /// empty one is for the adapter that the plugin picks.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub debug_adapters: BTreeMap<String, Vec<String>>,
    /// Files and directories, relative to the project, that the tree shows but that are neither
    /// searched nor watched. The key is from when only directories could be excluded.
    #[serde(rename = "excluded_dirs")]
    pub excluded_paths: Vec<PathBuf>,
    /// Patterns for more of them, as [`neruvik_watch::matches_pattern`] reads them.
    pub excluded_patterns: Vec<String>,
    /// How diffs are drawn in this project, when it keeps its own.
    pub diff: Option<crate::diff_view::Look>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct RunConfig {
    pub name: String,
    pub program: String,
    pub args: String,
    pub directory: String,
    pub variables: String,
    pub before: String,
    /// It can be started again while it runs, without a question.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub allow_several: bool,
    /// The ID of the run target; without one it runs on this computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// What the project has that this one was detected from, such as `package.json:.:build`. A
    /// configuration that the person changed keeps it, so that it takes the place of that one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected: Option<String>,
}

impl Settings {
    /// The adapter that the project names for a debugger, or none for that of its plugin.
    pub fn adapter_of(&self, debugger: &str) -> Vec<String> {
        let own = self.debug_adapters.get(debugger);
        own.unwrap_or(&self.debug_adapter).clone()
    }

    /// What the person excluded from the project.
    pub fn exclusions(&self) -> neruvik_watch::Exclusions {
        neruvik_watch::Exclusions {
            paths: self.excluded_paths.clone(),
            patterns: self.excluded_patterns.clone(),
        }
    }

    pub fn environment_names(&self) -> Vec<String> {
        if self.environments.is_empty() {
            vec!["Local".into(), "Staging".into()]
        } else {
            self.environments.keys().cloned().collect()
        }
    }

    pub fn variables(&self, environment: &str) -> BTreeMap<String, String> {
        self.environments
            .get(environment)
            .cloned()
            .unwrap_or_default()
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<PathBuf>,
    pub active: Option<PathBuf>,
    /// The panes, when the editor is split.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) panes: Option<crate::panes::Layout>,
    pub environment: Option<String>,
    /// The environment picked above each `.http` file.
    pub http_environments: BTreeMap<PathBuf, crate::http::Choice>,
    pub run: Option<String>,
    /// What the chosen configuration was detected from, if it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_detected: Option<String>,
    /// The runner of the test explorer and where its tests run.
    pub(crate) tests: crate::testing::Choice,
    /// Whether the agent was open. None in a project that was never opened, or was closed by a
    /// version that did not keep it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<bool>,
    /// Commands typed in the Polecenia mode of the terminal, oldest first.
    pub terminal_history: Vec<String>,
    /// How the runs ended, and what is pinned in the Run panel.
    pub(crate) programs: crate::runs::Memory,
    /// The reviews of pull requests that have no verdict yet.
    pub(crate) reviews: crate::review::Memory,
}

pub fn read_json<T: Default + DeserializeOwned>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

pub fn write_json(path: &Path, data: &impl Serialize) -> io::Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(data)?)
}

pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    write_atomic_checked(path, data, || Ok(()))
}

/// Check the destination after preparing the replacement, just before publishing it.
pub fn write_atomic_checked(
    path: &Path,
    data: &[u8],
    check: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other(t!("workspace.no_parent").into_owned()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(data)?;
    check()?;
    // Keep the temporary file private and inherit the destination's latest permissions.
    if let Ok(metadata) = path.metadata() {
        temporary
            .as_file()
            .set_permissions(metadata.permissions())?;
    }
    temporary.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// The variable that moves Neruvik's own settings folder, so QA runs and experiments
/// leave the person's preferences and recent projects alone.
pub const CONFIG_DIR_VAR: &str = "NERUVIK_CONFIG_DIR";

pub fn recent_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(CONFIG_DIR_VAR).filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir).join("recent.json"));
    }
    let current = directories::ProjectDirs::from("", "Neruvik", "Neruvik")?
        .config_dir()
        .to_path_buf();
    let legacy = directories::ProjectDirs::from("", "Kern", "Kern")
        .map(|dirs| dirs.config_dir().to_path_buf());
    Some(config_dir(current, legacy).join("recent.json"))
}

/// The folder for preferences and recent projects. The folder from before the rename
/// moves to the new place the first time; if it cannot move, it stays in use.
fn config_dir(current: PathBuf, legacy: Option<PathBuf>) -> PathBuf {
    let Some(legacy) = legacy.filter(|legacy| legacy.is_dir() && !current.exists()) else {
        return current;
    };
    let moved = current
        .parent()
        .is_none_or(|parent| fs::create_dir_all(parent).is_ok())
        && fs::rename(&legacy, &current).is_ok();
    if moved { current } else { legacy }
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        if cfg!(unix) {
            dirs.push(dir.into());
        }
    }
    if let Some(user) = directories::UserDirs::new() {
        let home = user.home_dir();
        for dir in [
            ".cargo/bin",
            "go/bin",
            ".local/bin",
            ".local/share/neruvik/tools/bin",
            ".local/share/neruvik/tools/node_modules/.bin",
            // Where scripts/install-language-tools.sh put the servers before the rename.
            ".local/share/kern/tools/bin",
            ".local/share/kern/tools/node_modules/.bin",
            ".npm-global/bin",
            ".claude/local",
            "AppData/Roaming/npm",
        ] {
            dirs.push(home.join(dir));
        }
        // Apps started from a desktop launcher do not inherit the PATH that nvm sets up in the shell.
        if let Ok(versions) = fs::read_dir(home.join(".nvm/versions/node")) {
            let mut found: Vec<_> = versions
                .flatten()
                .map(|entry| entry.path().join("bin"))
                .collect();
            found.sort();
            dirs.extend(found.into_iter().rev());
        }
    }
    dirs
}

/// Whether a program can be found on the search path.
pub fn find_tool(name: &str) -> bool {
    find_in(&search_dirs(), name, extensions()).is_some()
}

/// The endings of programs. npm, pnpm, yarn and Composer are scripts on Windows, and npm puts
/// one without an ending, for Unix shells, beside `npm.cmd`: that one is tried last.
fn extensions() -> &'static [&'static str] {
    if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    }
}

fn find_in(dirs: &[PathBuf], name: &str, extensions: &[&str]) -> Option<PathBuf> {
    if Path::new(name).components().count() != 1 {
        return None;
    }
    dirs.iter()
        .flat_map(|dir| {
            extensions
                .iter()
                .map(move |ext| dir.join(format!("{name}{ext}")))
        })
        .find(|path| path.is_file())
}

/// The search directories, probed once: they only change when the machine does.
fn cached_dirs() -> &'static [PathBuf] {
    static DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    DIRS.get_or_init(search_dirs)
}

thread_local! {
    /// Where QA runs keep their stand-ins for programs. Only for the thread that draws the
    /// app, so other tests in the same process still find the real ones.
    static TOOLS_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Take programs started from this thread from `dir` first. While it is set, an agent's CLI
/// that is not in it counts as not installed, so a QA run never spends anyone's tokens.
pub fn set_tools_dir(dir: Option<PathBuf>) {
    TOOLS_DIR.set(dir);
}

/// Where this thread takes programs from first, for a thread that works for it.
pub fn tools_dir() -> Option<PathBuf> {
    TOOLS_DIR.with_borrow(Clone::clone)
}

/// Resolve a program through the cached directories; only hits are remembered.
fn resolve(name: &str) -> Option<PathBuf> {
    static FOUND: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    if let Some(dir) = tools_dir() {
        let agent = crate::agent::ENGINES
            .iter()
            .any(|engine| engine.program() == name);
        let found = find_in(std::slice::from_ref(&dir), name, extensions());
        if found.is_some() || agent {
            return found;
        }
    }
    let found = FOUND.get_or_init(Mutex::default);
    if let Some(path) = found.lock().ok()?.get(name) {
        return Some(path.clone());
    }
    let path = find_in(cached_dirs(), name, extensions())?;
    if let Ok(mut found) = found.lock() {
        found.insert(name.to_owned(), path.clone());
    }
    Some(path)
}

pub fn locate(name: &str) -> Option<PathBuf> {
    resolve(name)
}

pub fn tool(name: &str) -> Command {
    let dirs = cached_dirs();
    // Resolve here too, since Windows can search the parent's PATH when spawning.
    let mut command = Command::new(resolve(name).unwrap_or_else(|| name.into()));
    if let Ok(path) = std::env::join_paths(dirs) {
        command.env("PATH", path);
    }
    hide_console(&mut command);
    command
}

// A GUI-subsystem app on Windows would otherwise open a console window for every child.
fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

pub struct Task {
    /// Stays the same while the project changes, whatever the label says.
    pub id: String,
    pub label: String,
    pub directory: PathBuf,
    pub args: Vec<OsString>,
}

impl Task {
    fn new(id: &str, label: impl Into<String>, root: &Path, args: &[&str]) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            directory: root.into(),
            args: args.iter().map(OsString::from).collect(),
        }
    }
}

pub fn framework_host() -> neruvik_plugin_host::Host {
    let plugin = crate::native_plugins::framework_registration();
    #[cfg(test)]
    if let Some(directory) = std::env::var_os("NERUVIK_QA_FRAMEWORK_PLUGIN_DIR") {
        return neruvik_plugin_host::Host::installed_bundled_at(plugin, directory.into());
    }
    crate::native_plugins::bundled(plugin, true)
}

pub fn discover_frameworks(client: &neruvik_plugin_host::Client, root: &Path) -> Vec<Detected> {
    use neruvik_plugin_host::{Effect, RequestOptions};
    for _ in 0..20 {
        match client.invoke(
            neruvik_framework::DISCOVER,
            &root,
            RequestOptions {
                locale: &rust_i18n::locale(),
                timeout: std::time::Duration::from_secs(5),
                effect: Effect::ReadOnly,
            },
        ) {
            Ok(found) => return found,
            Err(neruvik_plugin_host::Error::Stopping) => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(_) => break,
        }
    }
    Vec::new()
}

#[cfg(test)]
fn plugins(root: &Path) -> Vec<Detected> {
    discover_frameworks(&framework_host().client(), root)
}

pub fn tasks(root: &Path, frameworks: &[Detected], disabled: &[String]) -> Vec<Task> {
    let mut tasks = Vec::new();
    if root.join("Cargo.toml").is_file() {
        tasks.push(Task::new(
            "cargo:test",
            t!("workspace.cargo_tests"),
            root,
            &["cargo", "test"],
        ));
    }
    if root.join("go.mod").is_file() {
        tasks.push(Task::new(
            "go:test",
            t!("workspace.go_tests"),
            root,
            &["go", "test", "./..."],
        ));
    }
    if root.join("vendor/bin/phpunit").is_file() {
        tasks.push(Task::new(
            "phpunit",
            "PHPUnit",
            root,
            &["php", "vendor/bin/phpunit"],
        ));
    }
    if root.join("Makefile").is_file() {
        tasks.push(Task::new(
            "make",
            t!("workspace.make_default"),
            root,
            &["make"],
        ));
    }
    for plugin in frameworks {
        if !disabled.iter().any(|id| id == plugin.kind.id()) {
            let directory = root.join(&plugin.directory);
            tasks.extend(plugin.tasks.iter().map(|task| Task {
                id: framework_task_id(plugin, &task.args),
                label: task.label.clone(),
                directory: directory.clone(),
                args: task.args.iter().map(OsString::from).collect(),
            }));
        }
    }
    // A framework may already offer a script, under a name that says more.
    for script in crate::runs::detect::scripts(root) {
        if !tasks.iter().any(|task| task.id == script.id) {
            tasks.push(script);
        }
    }
    tasks
}

/// A script of `package.json` is the same one whichever of the two found it.
fn framework_task_id(plugin: &Detected, args: &[String]) -> String {
    let directory: Vec<_> = plugin
        .directory
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    let directory = if directory.is_empty() {
        ".".into()
    } else {
        directory.join("/")
    };
    match args {
        [manager, run, script]
            if run == "run" && neruvik_framework::PACKAGE_MANAGERS.contains(&manager.as_str()) =>
        {
            format!("package.json:{directory}:{script}")
        }
        _ => format!(
            "{}:{directory}:{}",
            plugin.kind.id(),
            args.get(1..).unwrap_or_default().join(" ")
        ),
    }
}

pub fn git_branch(root: &Path) -> Option<String> {
    let result = tool("git")
        .current_dir(root)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).trim().to_owned())
        .filter(|branch| !branch.is_empty())
}

pub fn terminal(
    root: &Path,
    line: &str,
    variables: &BTreeMap<String, String>,
    ctx: &egui::Context,
) -> Job {
    let (shell, flag) = if cfg!(windows) {
        ("cmd.exe", "/C")
    } else {
        ("/bin/sh", "-c")
    };
    let mut command = tool(shell);
    command
        .arg(flag)
        .arg(line)
        .current_dir(root)
        .envs(variables);
    run_command(command, None, ctx)
}

pub fn ask(command: Command, prompt: String, ctx: &egui::Context) -> Job {
    run_command(command, Some(prompt), ctx)
}

/// Like [`ask`], but stdin stays open after `first`: [`Job::send`] writes more lines,
/// and [`Job::close_input`] ends the input so the program can finish.
pub fn converse(command: Command, first: String, ctx: &egui::Context) -> Job {
    let (input, more) = mpsc::channel();
    let mut job = start_steps(vec![(None, command)], Some(first), Some(more), ctx);
    job.input = Some(input);
    job
}

pub enum JobEvent {
    Output(String),
    /// From the standard error, of a job that keeps it apart, see [`run_apart`].
    Errors(String),
    Done(JobResult),
}

/// How a background job ended.
#[derive(Debug, Clone, PartialEq)]
pub enum JobResult {
    Exited(std::process::ExitStatus),
    Stopped,
    /// It was stopped here, but what ends it in its run target failed: it may still run there.
    MayRun,
    NoResult,
    Failed(String),
    /// What the program needs to start was not there, such as its run target. The program is not
    /// to blame.
    NotStarted(String),
    /// The client of the run target failed while the program ran, for example because its
    /// connection was lost. The program is not to blame here either.
    TargetFailed(String),
}

impl JobResult {
    pub fn success(&self) -> bool {
        matches!(self, Self::Exited(status) if status.success())
    }

    /// The person stopped it.
    pub fn was_stopped(&self) -> bool {
        matches!(self, Self::Stopped | Self::MayRun)
    }
}

impl std::fmt::Display for JobResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exited(status) => write!(f, "{status}"),
            Self::Stopped => f.write_str(&t!("job.stopped")),
            Self::MayRun => f.write_str(&t!("targets.stop.may_run")),
            Self::NoResult => f.write_str(&t!("job.no_result")),
            Self::Failed(error) | Self::NotStarted(error) | Self::TargetFailed(error) => {
                f.write_str(error)
            }
        }
    }
}

pub struct Job {
    pub events: Receiver<JobEvent>,
    cancel: mpsc::Sender<()>,
    /// The same for what is prepared before a program starts.
    cancelled: Cancel,
    /// The program runs in another place, and ending it there takes a while.
    pub elsewhere: bool,
    /// Lines for the program's stdin, while it is open.
    input: Option<mpsc::Sender<String>>,
}

impl Job {
    /// Write a line to the program's stdin; false when the input is already closed.
    pub fn send(&self, line: String) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| input.send(line).is_ok())
    }

    /// Close stdin, so a program reading it to the end can finish.
    pub fn close_input(&mut self) {
        self.input = None;
    }

    /// Ends the program. Unlike dropping the job, this lets the rest of the events be read.
    pub fn stop(&self) {
        self.cancelled.set();
        let _ = self.cancel.send(());
    }
}

/// A job that a test plays: what it writes, and whether it was asked to end.
#[cfg(test)]
pub(crate) struct Played {
    pub events: mpsc::SyncSender<JobEvent>,
    stopped: Receiver<()>,
}

#[cfg(test)]
impl Played {
    pub(crate) fn new(elsewhere: bool) -> (Self, Job) {
        let (sender, events) = mpsc::sync_channel(64);
        let (cancel, stopped) = mpsc::channel();
        let job = Job {
            events,
            cancel,
            cancelled: Cancel::default(),
            elsewhere,
            input: None,
        };
        let played = Self {
            events: sender,
            stopped,
        };
        (played, job)
    }

    pub(crate) fn write(&self, text: &str) {
        self.events.send(JobEvent::Output(text.into())).unwrap();
    }

    pub(crate) fn end(&self, result: JobResult) {
        self.events.send(JobEvent::Done(result)).unwrap();
    }

    /// Whether it was asked to end since the last look.
    pub(crate) fn asked_to_end(&self) -> bool {
        self.stopped.try_recv().is_ok()
    }
}

/// Follows a job of its own on another thread. `work` writes the events, looks whether it was
/// asked to end, and returns how it ended.
pub(crate) fn relay(
    elsewhere: bool,
    ctx: &egui::Context,
    work: impl FnOnce(&mpsc::SyncSender<JobEvent>, &Cancel) -> JobResult + Send + 'static,
) -> Job {
    let (sender, events) = mpsc::sync_channel(64);
    let (cancel, _) = mpsc::channel();
    let cancelled = Cancel::default();
    let (asked, ctx, tools) = (cancelled.clone(), ctx.clone(), tools_dir());
    std::thread::spawn(move || {
        set_tools_dir(tools);
        let result = work(&sender, &asked);
        let _ = sender.send(JobEvent::Done(result));
        ctx.request_repaint();
    });
    Job {
        events,
        cancel,
        cancelled,
        elsewhere,
        input: None,
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A command with what is shown for it.
pub struct Prepared {
    /// The name of the run target.
    pub target: String,
    pub label: String,
    pub program: Program,
    /// Commands that end what it started in another place.
    pub stops: Stops,
    /// What its exit codes mean there.
    pub exits: Vec<Exit>,
}

/// What a step that runs in another place needs besides its command.
#[derive(Default)]
struct Elsewhere {
    /// The name of the run target.
    target: Option<String>,
    stops: Stops,
    exits: Vec<Exit>,
}

/// One program of a job.
pub struct Step {
    pub label: Option<String>,
    pub work: Work,
}

type Prepare = Box<dyn FnOnce(&Cancel) -> Result<Prepared, JobResult> + Send>;

pub enum Work {
    Command(Command),
    /// Finds the command out on the thread of the job.
    Prepare(Prepare),
}

impl From<(Option<String>, Command)> for Step {
    fn from((label, command): (Option<String>, Command)) -> Self {
        Self {
            label,
            work: Work::Command(command),
        }
    }
}

fn run_command(command: Command, input: Option<String>, ctx: &egui::Context) -> Job {
    run_steps(vec![(None, command)], input, ctx)
}

pub fn run_steps(
    steps: Vec<(Option<String>, Command)>,
    input: Option<String>,
    ctx: &egui::Context,
) -> Job {
    start_steps(steps, input, None, ctx)
}

/// Runs steps one after another until one fails. Some may be prepared on the job's thread.
pub fn run_prepared(steps: Vec<Step>, ctx: &egui::Context) -> Job {
    start(steps, None, None, false, ctx)
}

/// Like [`run_prepared`] for a report on a stream: what the program writes to its standard error
/// comes as [`JobEvent::Errors`], so that it never lands inside a line of the standard output.
pub fn run_apart(steps: Vec<Step>, ctx: &egui::Context) -> Job {
    start(steps, None, None, true, ctx)
}

fn start_steps(
    steps: Vec<(Option<String>, Command)>,
    input: Option<String>,
    more: Option<Receiver<String>>,
    ctx: &egui::Context,
) -> Job {
    let steps = steps.into_iter().map(Step::from).collect();
    start(steps, input, more, false, ctx)
}

fn start(
    steps: Vec<Step>,
    input: Option<String>,
    mut more: Option<Receiver<String>>,
    apart: bool,
    ctx: &egui::Context,
) -> Job {
    let (tx, events) = mpsc::sync_channel(64);
    let (cancel, stopped) = mpsc::channel();
    let ctx = ctx.clone();
    let cancelled = Cancel::default();
    let cancel_steps = cancelled.clone();
    let elsewhere = steps
        .iter()
        .any(|step| matches!(step.work, Work::Prepare(_)));
    let tools = tools_dir();
    std::thread::spawn(move || {
        set_tools_dir(tools);
        let mut status = JobResult::NoResult;
        for step in steps {
            let prepared = match step.work {
                Work::Command(command) => Ok((step.label, command.into(), Elsewhere::default())),
                Work::Prepare(prepare) => prepare(&cancel_steps).map(|ready| {
                    let place = Elsewhere {
                        target: Some(ready.target),
                        stops: ready.stops,
                        exits: ready.exits,
                    };
                    (Some(ready.label), ready.program, place)
                }),
            };
            let (
                label,
                Program {
                    command,
                    input: own,
                    ..
                },
                place,
            ) = match prepared {
                Ok(_) if cancel_steps.is_set() => {
                    status = JobResult::Stopped;
                    break;
                }
                Ok(prepared) => prepared,
                Err(result) => {
                    status = result;
                    break;
                }
            };
            if let Some(label) = label {
                let _ = tx.send(JobEvent::Output(format!("› {label}\n")));
            }
            let program = command.get_program().to_string_lossy().into_owned();
            let input = match input.clone() {
                Some(prompt) => Input::Agent(prompt, more.take()),
                None => Input::Program(own),
            };
            let target = place.target;
            let errors = Tail::default();
            let streams = if apart {
                Streams::Apart(&errors)
            } else if place.exits.is_empty() {
                Streams::Together
            } else {
                Streams::Both(&errors)
            };
            let finished = execute(command, input, streams, place.stops, &tx, &stopped, &ctx);
            status = finished.unwrap_or_else(|error| match target {
                // The client of the target is missing: the project is not to blame.
                Some(target) => JobResult::NotStarted(format!("{target}: {program}: {error}")),
                None => JobResult::Failed(error.to_string()),
            });
            let errors = errors.text();
            let meaning = |exit: &&Exit| match &status {
                JobResult::Exited(status) => exit.explains(status.code(), &errors),
                _ => false,
            };
            match place.exits.iter().find(meaning) {
                Some(exit) if exit.stderr.is_empty() && !exit.client => {
                    let _ = tx.send(JobEvent::Output(format!("\n› {}\n", exit.message)));
                }
                Some(exit) => status = JobResult::TargetFailed(exit.message.clone()),
                None => {}
            }
            let succeeded = status.success();
            if !succeeded {
                break;
            }
        }
        let _ = tx.send(JobEvent::Done(status));
        ctx.request_repaint();
    });
    Job {
        events,
        cancel,
        cancelled,
        elsewhere,
        input: None,
    }
}

/// Lets a program and what it starts be ended together.
pub(crate) fn own_group(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// What a program reads from its standard input.
enum Input {
    /// The prompt of the agent, and the lines after it. Its errors are shown at the end.
    Agent(String, Option<Receiver<String>>),
    /// All there is.
    Program(String),
}

/// How the output of a program and its errors are read.
#[derive(Clone, Copy)]
enum Streams<'a> {
    /// From one pipe, so that they come in the order in which they were written.
    Together,
    /// From two pipes, because the end of the errors tells why the program ended. What is written
    /// to both at almost the same time can come in another order.
    Both(&'a Tail),
    /// As events of their own, see [`run_apart`].
    Apart(&'a Tail),
}

/// The end of what a program wrote to its standard error.
#[derive(Clone, Default)]
struct Tail(Arc<Mutex<String>>);

impl Tail {
    const LONGEST: usize = 4096;

    fn add(&self, text: &str) {
        let mut kept = self.lock();
        kept.push_str(text);
        let over = kept.len().saturating_sub(Self::LONGEST);
        let start = kept.ceil_char_boundary(over);
        kept.drain(..start);
    }

    fn text(&self) -> String {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Ends a program because the person stopped it.
fn end(
    stops: Stops,
    child: &mut std::process::Child,
    tx: &mpsc::SyncSender<JobEvent>,
) -> JobResult {
    if stops.run(child) {
        return JobResult::Stopped;
    }
    let notice = t!("targets.stop.may_run");
    let _ = tx.send(JobEvent::Output(format!("\n› {notice}\n")));
    JobResult::MayRun
}

/// Hands a program that was just started what it reads.
fn write_input(child: &mut std::process::Child, input: Input) {
    match input {
        Input::Program(text) => process::feed(child, text),
        Input::Agent(input, more) => {
            if let Some(mut pipe) = child.stdin.take() {
                std::thread::spawn(move || {
                    if pipe.write_all(input.as_bytes()).is_err() || pipe.flush().is_err() {
                        return;
                    }
                    // Later lines until the job drops its sender; then the pipe closes.
                    for line in more.into_iter().flatten() {
                        if pipe.write_all(line.as_bytes()).is_err() || pipe.flush().is_err() {
                            break;
                        }
                    }
                });
            }
        }
    }
}

fn execute(
    mut command: Command,
    input: Input,
    streams: Streams<'_>,
    stops: Stops,
    tx: &mpsc::SyncSender<JobEvent>,
    stopped: &Receiver<()>,
    ctx: &egui::Context,
) -> io::Result<JobResult> {
    own_group(&mut command);
    command.env("NO_COLOR", "1");
    let mut agent_stderr = matches!(input, Input::Agent(..))
        .then(tempfile::tempfile)
        .transpose()?;
    let mut both = None;
    let (stdout, stderr) = if let Some(log) = &agent_stderr {
        (Stdio::piped(), Stdio::from(log.try_clone()?))
    } else if matches!(streams, Streams::Together) {
        let (reader, writer) = io::pipe()?;
        both = Some(reader);
        (Stdio::from(writer.try_clone()?), Stdio::from(writer))
    } else {
        (Stdio::piped(), Stdio::piped())
    };
    let mut child = command
        .stdout(stdout)
        .stderr(stderr)
        .stdin(match &input {
            Input::Agent(..) => Stdio::piped(),
            Input::Program(text) => process::stdin(text),
        })
        .spawn()?;
    // It holds the writing end of the pipe, which would never end.
    drop(command);
    write_input(&mut child, input);
    let (errors, apart) = match streams {
        Streams::Together => (None, false),
        Streams::Both(tail) => (Some(tail.clone()), false),
        Streams::Apart(tail) => (Some(tail.clone()), true),
    };
    let streams = [
        both.map(|s| (Box::new(s) as Box<dyn Read + Send>, None)),
        child
            .stdout
            .take()
            .map(|s| (Box::new(s) as Box<dyn Read + Send>, None)),
        child
            .stderr
            .take()
            .map(|s| (Box::new(s) as Box<dyn Read + Send>, errors)),
    ];
    let output = Arc::new(Output {
        forwarding: Mutex::new(true),
        sending: AtomicUsize::new(0),
        waiting: AtomicUsize::new(0),
    });
    let readers: Vec<_> = streams
        .into_iter()
        .flatten()
        .map(|(mut stream, tail)| {
            let tx = tx.clone();
            let ctx = ctx.clone();
            let output = Arc::clone(&output);
            std::thread::spawn(move || {
                let mut buf = [0; 4096];
                let mut decoder = Utf8Decoder::default();
                let event = if apart && tail.is_some() {
                    JobEvent::Errors
                } else {
                    JobEvent::Output
                };
                while let Ok(count @ 1..) = stream.read(&mut buf) {
                    let text = decoder.decode(&buf[..count]);
                    if text.is_empty() {
                        continue;
                    }
                    if let Some(tail) = &tail {
                        tail.add(&text);
                    }
                    match output.forward(&tx, event(text)) {
                        Forwarded::Sent => ctx.request_repaint(),
                        // Keep reading so a background process does not die of
                        // SIGPIPE; its output just goes nowhere.
                        Forwarded::Dropped => {}
                        Forwarded::Closed => return,
                    }
                }
                let rest = decoder.finish();
                if !rest.is_empty() && output.forward(&tx, event(rest)) == Forwarded::Sent {
                    ctx.request_repaint();
                }
            })
        })
        .collect();
    let status = loop {
        if stopped
            .recv_timeout(std::time::Duration::from_millis(60))
            .is_ok()
        {
            return Ok(end(stops, &mut child, tx));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
    };
    if !drain_readers(readers, &output.sending) {
        output.stop_forwarding();
        // What the readers already admitted reaches the UI before the notice and
        // before whatever the next step prints.
        output.flush();
        let _ = tx.send(JobEvent::Output(format!(
            "\n› {}\n",
            t!("job.background_still_running")
        )));
    }
    if !status.success()
        && let Some(log) = &mut agent_stderr
    {
        log.rewind()?;
        let mut details = Vec::new();
        log.take(8000).read_to_end(&mut details)?;
        let _ = tx.send(JobEvent::Output(
            String::from_utf8_lossy(&details).into_owned(),
        ));
    }
    Ok(JobResult::Exited(status))
}

/// How long the output readers may stay idle in `read` after the task's process has
/// exited. They normally hit EOF at once; a background child that inherited the pipes
/// keeps them open, and the task must not wait for it.
const READER_GRACE: Duration = Duration::from_millis(300);

/// How long the readers may keep handing output to a slow UI after the task's
/// process has exited. Past it, output still arriving is taken to come from a
/// background process that keeps writing, and the task finishes anyway.
const DRAIN_LIMIT: Duration = Duration::from_secs(3);

/// The output readers' shared state.
struct Output {
    /// Cleared when the task finishes without waiting for its readers, so a
    /// background process left behind cannot write into the next step's output.
    forwarding: Mutex<bool>,
    /// Readers waiting for room in the event channel.
    sending: AtomicUsize,
    /// Readers holding output admitted before forwarding stopped, still waiting for
    /// room in the event channel.
    waiting: AtomicUsize,
}

#[derive(Debug, PartialEq, Eq)]
enum Forwarded {
    Sent,
    /// Forwarding was stopped.
    Dropped,
    /// The job is gone.
    Closed,
}

impl Output {
    /// Hands a piece of output to the UI, waiting while the channel is full. Once forwarding has
    /// stopped, text that is not already waiting for room is dropped; text that is
    /// waiting was captured while the task still ran, so it is still delivered.
    fn forward(&self, tx: &mpsc::SyncSender<JobEvent>, event: JobEvent) -> Forwarded {
        self.sending.fetch_add(1, Ordering::SeqCst);
        let first = {
            // Held across the first send, so nothing new gets past `stop_forwarding`.
            let forwarding = self
                .forwarding
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *forwarding {
                match tx.try_send(event) {
                    Ok(()) => Ok(Forwarded::Sent),
                    Err(mpsc::TrySendError::Disconnected(_)) => Ok(Forwarded::Closed),
                    Err(mpsc::TrySendError::Full(back)) => {
                        self.waiting.fetch_add(1, Ordering::SeqCst);
                        Err(back)
                    }
                }
            } else {
                Ok(Forwarded::Dropped)
            }
        };
        let was_waiting = first.is_err();
        let result = first.unwrap_or_else(|mut event| {
            loop {
                std::thread::sleep(Duration::from_millis(5));
                match tx.try_send(event) {
                    Ok(()) => break Forwarded::Sent,
                    Err(mpsc::TrySendError::Disconnected(_)) => break Forwarded::Closed,
                    Err(mpsc::TrySendError::Full(back)) => event = back,
                }
            }
        });
        if was_waiting {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
        self.sending.fetch_sub(1, Ordering::SeqCst);
        result
    }

    /// Waits until everything admitted before `stop_forwarding` is in the channel.
    /// Call it after `stop_forwarding`, which leaves nothing new to admit.
    fn flush(&self) {
        while self.waiting.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn stop_forwarding(&self) {
        *self
            .forwarding
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
    }
}

/// How long a stopped task gets to handle SIGTERM before its process group is killed.
#[cfg(unix)]
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Waits for the readers to reach EOF; false when some still wait for output after
/// [`READER_GRACE`], which leaves them running detached until the pipe closes or the
/// job is dropped. A reader handing output to a slow UI (`sending` above zero) is
/// still busy with the task's own output, so the grace starts over, but only within
/// [`DRAIN_LIMIT`].
fn drain_readers(readers: Vec<std::thread::JoinHandle<()>>, sending: &AtomicUsize) -> bool {
    let started = Instant::now();
    let mut idle_since = started;
    while readers.iter().any(|reader| !reader.is_finished()) {
        if sending.load(Ordering::SeqCst) > 0 && started.elapsed() < DRAIN_LIMIT {
            idle_since = Instant::now();
        } else if idle_since.elapsed() >= READER_GRACE {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut all = true;
    for reader in readers {
        if reader.is_finished() {
            let _ = reader.join();
        } else {
            all = false;
        }
    }
    all
}

/// Turns a byte stream read in arbitrary pieces into text, holding back a character
/// split between two pieces until the rest of it arrives.
#[derive(Debug, Default)]
struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    /// Text for the bytes so far; invalid bytes become U+FFFD, an unfinished
    /// character at the end waits for the next call.
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        let mut start = 0;
        loop {
            match std::str::from_utf8(&self.pending[start..]) {
                Ok(valid) => {
                    text.push_str(valid);
                    start = self.pending.len();
                    break;
                }
                Err(error) => {
                    let valid = &self.pending[start..start + error.valid_up_to()];
                    text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    start += error.valid_up_to();
                    let Some(invalid) = error.error_len() else {
                        break;
                    };
                    text.push(char::REPLACEMENT_CHARACTER);
                    start += invalid;
                }
            }
        }
        self.pending.drain(..start);
        text
    }

    /// The bytes of a character the stream ended in the middle of, as U+FFFD.
    fn finish(self) -> String {
        String::from_utf8_lossy(&self.pending).into_owned()
    }
}

/// Stops a task's process and everything it started: on Unix SIGTERM to the process
/// group, [`STOP_GRACE`] to exit, then SIGKILL to whatever is left.
pub(crate) fn stop_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        signal_group(group, libc::SIGTERM);
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            // Reap the leader as soon as it exits, so only live members keep the group.
            let _ = child.try_wait();
            if !signal_group(group, 0) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        signal_group(group, libc::SIGKILL);
    }
    #[cfg(windows)]
    kill_tree(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// Ends a process that another one started and left, with its group.
pub(crate) fn kill_group(process: u32) {
    #[cfg(unix)]
    if let Ok(group) = libc::pid_t::try_from(process) {
        signal_group(group, libc::SIGKILL);
    }
    #[cfg(windows)]
    kill_tree(process);
}

#[cfg(windows)]
fn kill_tree(process: u32) {
    let mut taskkill = Command::new("taskkill");
    hide_console(&mut taskkill);
    let _ = taskkill
        .args(["/F", "/T", "/PID", &process.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Sends `signal` to every process in `group`; false when the group has no processes.
#[cfg(unix)]
fn signal_group(group: libc::pid_t, signal: libc::c_int) -> bool {
    // SAFETY: killpg takes plain integers and touches no memory of this process.
    unsafe { libc::killpg(group, signal) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_can_keep_the_standard_error_apart() {
        let command = |program: &str, args: &[&str]| {
            let mut command = tool(program);
            command.args(args);
            Step::from((None, command))
        };
        let step = if cfg!(windows) {
            command("cmd.exe", &["/C", "echo out& echo err 1>&2"])
        } else {
            command("sh", &["-c", "echo out; echo err >&2"])
        };
        let job = run_apart(vec![step], &egui::Context::default());
        let (mut output, mut errors) = (String::new(), String::new());
        loop {
            match job.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                JobEvent::Output(text) => output.push_str(&text),
                JobEvent::Errors(text) => errors.push_str(&text),
                JobEvent::Done(_) => break,
            }
        }
        assert_eq!((output.trim(), errors.trim()), ("out", "err"));
    }

    #[test]
    fn output_and_errors_come_in_the_order_they_were_written() {
        let command = if cfg!(windows) {
            let mut command = tool("cmd.exe");
            let script = "for /L %i in (1,1,100) do @(echo out %i& echo err %i 1>&2)";
            command.args(["/C", script]);
            command
        } else {
            let mut command = tool("sh");
            let script = "for i in $(seq 100); do echo out $i; echo err $i >&2; done";
            command.args(["-c", script]);
            command
        };
        let job = run_prepared(vec![Step::from((None, command))], &egui::Context::default());
        let mut output = String::new();
        loop {
            match job.events.recv_timeout(Duration::from_secs(30)).unwrap() {
                JobEvent::Output(text) => output.push_str(&text),
                JobEvent::Errors(text) => panic!("apart: {text}"),
                JobEvent::Done(_) => break,
            }
        }
        let lines: Vec<_> = output.lines().map(str::trim).collect();
        let expected: Vec<_> = (1..=100)
            .flat_map(|i| [format!("out {i}"), format!("err {i}")])
            .collect();
        assert_eq!(lines, expected);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_replacement_preserves_permissions_changed_during_validation() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir()?;
        let path = temp.path().join("notes.txt");
        fs::write(&path, "original")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;

        write_atomic_checked(&path, b"edited", || {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
        })?;

        assert_eq!(fs::read_to_string(&path)?, "edited");
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
        Ok(())
    }

    #[test]
    fn settings_from_before_the_rename_move_to_the_new_folder() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let legacy = temp.path().join("Kern/config");
        let current = temp.path().join("Neruvik/config");
        fs::create_dir_all(&legacy)?;
        fs::write(legacy.join("recent.json"), "[]")?;
        assert_eq!(config_dir(current.clone(), Some(legacy.clone())), current);
        assert_eq!(fs::read_to_string(current.join("recent.json"))?, "[]");
        assert!(!legacy.exists());

        // Once the new folder exists, an old one is ignored.
        fs::create_dir_all(&legacy)?;
        assert_eq!(config_dir(current.clone(), Some(legacy)), current);
        Ok(())
    }

    #[test]
    fn finds_frameworks_and_uses_actual_scripts() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("bin"))?;
        fs::write(root.join("bin/console"), "<?php")?;
        fs::write(
            root.join("composer.json"),
            r#"{"require":{"symfony/framework-bundle":"^7.0"}}"#,
        )?;
        let api = root.join("apps/api");
        fs::create_dir_all(&api)?;
        fs::write(
            api.join("package.json"),
            r#"{"packageManager":"pnpm@10","dependencies":{"@vercube/core":"^1"},"scripts":{"build":"vercube build"}}"#,
        )?;
        let loaded = plugins(root);
        assert_eq!(loaded.len(), 2);
        let discovered = tasks(root, &loaded, &[]);
        assert_eq!(discovered.len(), 3);
        // The script that the framework offers is not listed a second time as a script.
        assert_eq!(discovered[2].id, "package.json:apps/api:build");
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"@vercube/core":"^1"},"scripts":{"build":"x","lint":"x"}}"#,
        )?;
        fs::write(root.join("yarn.lock"), "")?;
        let at_root = tasks(root, &plugins(root), &[]);
        let labels: Vec<_> = at_root.iter().skip(2).map(|task| &task.label).collect();
        assert_eq!(labels, ["Vercube · build", "yarn run lint"]);
        assert_eq!(
            at_root[2].args,
            ["yarn", "run", "build"].map(OsString::from)
        );
        fs::remove_file(root.join("package.json"))?;
        assert_eq!(
            discovered[0].args,
            ["php", "bin/console", "debug:router", "--no-ansi"].map(OsString::from)
        );
        assert_eq!(discovered[2].directory, api);
        assert_eq!(
            discovered[2].args,
            ["pnpm", "run", "build"].map(OsString::from)
        );
        assert_eq!(tasks(root, &loaded, &["symfony".to_owned()]).len(), 1);
        Ok(())
    }
    #[test]
    fn a_batch_file_is_taken_before_the_script_for_unix_shells_beside_it() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dirs = [temp.path().to_path_buf()];
        let windows = [".exe", ".cmd", ".bat", ""];
        for file in ["npm", "npm.cmd", "composer", "composer.bat"] {
            fs::write(temp.path().join(file), "")?;
        }
        for (name, file) in [("npm", "npm.cmd"), ("composer", "composer.bat")] {
            assert_eq!(find_in(&dirs, name, &windows), Some(temp.path().join(file)));
        }
        Ok(())
    }

    #[test]
    fn environments_default_and_pass_variables_to_commands() {
        let mut settings = Settings::default();
        assert_eq!(settings.environment_names(), ["Local", "Staging"]);
        settings.environments.insert(
            "Staging".into(),
            BTreeMap::from([("NERUVIK_STAGE".to_owned(), "staging-es".to_owned())]),
        );
        settings
            .environments
            .insert("Local".into(), BTreeMap::new());
        assert_eq!(settings.environment_names(), ["Local", "Staging"]);
        let temp = tempfile::tempdir().unwrap();
        let line = if cfg!(windows) {
            "echo %NERUVIK_STAGE%"
        } else {
            "echo $NERUVIK_STAGE"
        };
        let job = terminal(
            temp.path(),
            line,
            &settings.variables("Staging"),
            &egui::Context::default(),
        );
        let mut output = String::new();
        while let JobEvent::Output(text) = job
            .events
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
        {
            output.push_str(&text);
        }
        assert_eq!(output.trim(), "staging-es");
    }

    #[test]
    #[ignore = "requires installed Symfony and Vercube fixtures"]
    fn runs_framework_tasks_in_real_projects() {
        let cases = [
            (
                "NERUVIK_TEST_SYMFONY",
                "Symfony · Routing",
                "_preview_error",
            ),
            ("NERUVIK_TEST_SYMFONY", "Symfony · DI Container", "Symfony"),
            ("NERUVIK_TEST_VERCUBE", "Vercube · test", "Vercube CLI"),
        ];
        for (variable, name, expected) in cases {
            let path = PathBuf::from(std::env::var_os(variable).expect(variable));
            let tasks = tasks(&path, &plugins(&path), &[]);
            let task = tasks.iter().find(|task| task.label == name).expect(name);
            let job = crate::runs::launch(
                &crate::run_targets::Launcher::local(&path),
                &crate::runs::from_task(&path, task),
                &BTreeMap::new(),
                &[],
                &egui::Context::default(),
            )
            .unwrap()
            .job;
            let mut output = String::new();
            loop {
                match job
                    .events
                    .recv_timeout(std::time::Duration::from_secs(30))
                    .unwrap()
                {
                    JobEvent::Output(text) | JobEvent::Errors(text) => output.push_str(&text),
                    JobEvent::Done(status) => {
                        assert!(status.success(), "{name}: {status} {output}");
                        break;
                    }
                }
            }
            assert!(output.contains(expected), "{name}: {output}");
            eprintln!("{name}: OK");
        }
    }

    #[test]
    fn decoder_joins_characters_split_at_any_byte() {
        let text = "zażółć 🦀 gęślą jaźń";
        let bytes = text.as_bytes();
        for cut in 0..=bytes.len() {
            let mut decoder = Utf8Decoder::default();
            let mut out = decoder.decode(&bytes[..cut]);
            out.push_str(&decoder.decode(&bytes[cut..]));
            out.push_str(&decoder.finish());
            assert_eq!(out, text, "cut at byte {cut}");
        }
        let mut decoder = Utf8Decoder::default();
        let one_by_one: String = bytes.iter().map(|b| decoder.decode(&[*b])).collect();
        assert_eq!(one_by_one, text);
    }

    #[test]
    fn decoder_replaces_invalid_bytes_and_an_unfinished_end() {
        let mut decoder = Utf8Decoder::default();
        assert_eq!(decoder.decode(b"a\xffb\xc4"), "a\u{FFFD}b");
        assert_eq!(decoder.decode(b"\x85!"), "ą!");
        assert_eq!(decoder.decode(b"\xf0\x9f"), "");
        assert_eq!(decoder.finish(), "\u{FFFD}");
    }

    /// Collects a job's output until it reports `Done`, failing after `limit`.
    #[cfg(unix)]
    fn finish(job: &Job, limit: std::time::Duration) -> (JobResult, String) {
        let deadline = std::time::Instant::now() + limit;
        let mut output = String::new();
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match job.events.recv_timeout(left) {
                Ok(JobEvent::Output(text) | JobEvent::Errors(text)) => output.push_str(&text),
                Ok(JobEvent::Done(status)) => return (status, output),
                Err(error) => panic!("job did not finish within {limit:?} ({error}): {output}"),
            }
        }
    }

    #[cfg(unix)]
    fn sh(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    /// Whether a process exists and is not a zombie.
    #[cfg(unix)]
    fn running(pid: &str) -> bool {
        Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .is_ok_and(|out| {
                let stat = String::from_utf8_lossy(&out.stdout);
                !stat.trim().is_empty() && !stat.trim_start().starts_with('Z')
            })
    }

    #[cfg(unix)]
    fn wait_until(limit: std::time::Duration, done: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + limit;
        while std::time::Instant::now() < deadline {
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        done()
    }

    #[cfg(unix)]
    #[test]
    fn output_keeps_characters_split_between_reads() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("polish.txt");
        // One ASCII byte first, so every 4 KiB read boundary falls inside a two-byte "ą".
        let text = format!("a{}", "ą".repeat(50_000));
        fs::write(&file, &text)?;
        let mut cat = Command::new("cat");
        cat.arg(&file);
        let job = run_steps(vec![(None, cat)], None, &egui::Context::default());
        let (status, output) = finish(&job, std::time::Duration::from_secs(20));
        assert!(status.success(), "{status}");
        assert!(!output.contains('\u{FFFD}'), "a character was cut in two");
        assert_eq!(output, text);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_background_child_does_not_keep_the_task_running() {
        let job = run_steps(
            vec![(None, sh("sleep 30 & echo $!"))],
            None,
            &egui::Context::default(),
        );
        let (status, output) = finish(&job, std::time::Duration::from_secs(5));
        assert!(status.success(), "{status}");
        let pid = output.lines().next().unwrap_or_default().trim().to_owned();
        assert!(!pid.is_empty(), "{output}");
        let _ = Command::new("kill").arg(&pid).status();
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_reader_still_gets_all_output() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("big.txt");
        // More than the event channel holds, but little enough for `cat` to finish
        // writing into the pipe and exit while nobody reads the events.
        let text = "0123456789abcdef".repeat(19 * 1024);
        fs::write(&file, &text)?;
        let mut cat = Command::new("cat");
        cat.arg(&file);
        let job = run_steps(vec![(None, cat)], None, &egui::Context::default());
        std::thread::sleep(READER_GRACE * 3);
        let (status, output) = finish(&job, std::time::Duration::from_secs(20));
        assert!(status.success(), "{status}");
        assert_eq!(output.len(), text.len());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_background_child_writing_nonstop_does_not_keep_the_task_running() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let pid_file = temp.path().join("pid");
        let script = format!("yes & echo $! > \"{}\"", pid_file.display());
        let job = run_steps(vec![(None, sh(&script))], None, &egui::Context::default());
        // Nobody reads the events, like a UI that cannot keep up.
        std::thread::sleep(DRAIN_LIMIT + READER_GRACE * 3);
        let pid = fs::read_to_string(&pid_file)?;
        let finished = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            finish(&job, std::time::Duration::from_secs(1))
        }));
        let _ = Command::new("kill").arg(pid.trim()).status();
        let (status, _) = finished.expect("the task waited for the background output");
        assert!(status.success(), "{status}");
        Ok(())
    }

    #[test]
    fn output_waiting_for_room_survives_stopping_the_forwarding() {
        let (tx, events) = mpsc::sync_channel(1);
        let output = Arc::new(Output {
            forwarding: Mutex::new(true),
            sending: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
        });
        assert_eq!(
            output.forward(&tx, JobEvent::Output("first".into())),
            Forwarded::Sent
        );
        let waiting = {
            let (output, tx) = (Arc::clone(&output), tx.clone());
            std::thread::spawn(move || output.forward(&tx, JobEvent::Output("pending".into())))
        };
        while output.sending.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        output.stop_forwarding();
        assert_eq!(
            output.forward(&tx, JobEvent::Output("late".into())),
            Forwarded::Dropped
        );
        let mut received = Vec::new();
        while received.len() < 2 {
            match events.recv_timeout(Duration::from_secs(5)) {
                Ok(JobEvent::Output(text)) => received.push(text),
                _ => panic!("the pending output was lost"),
            }
        }
        assert_eq!(received, ["first", "pending"]);
        assert_eq!(waiting.join().ok(), Some(Forwarded::Sent));
    }

    #[test]
    fn flushing_puts_waiting_output_ahead_of_what_follows() {
        let (tx, events) = mpsc::sync_channel(1);
        let output = Arc::new(Output {
            forwarding: Mutex::new(true),
            sending: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
        });
        assert_eq!(
            output.forward(&tx, JobEvent::Output("first".into())),
            Forwarded::Sent
        );
        let waiting = {
            let (output, tx) = (Arc::clone(&output), tx.clone());
            std::thread::spawn(move || output.forward(&tx, JobEvent::Output("pending".into())))
        };
        while output.waiting.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        // The UI catches up only after the cutoff.
        let consumer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let mut received = Vec::new();
            while let Ok(JobEvent::Output(text)) = events.recv_timeout(Duration::from_secs(5)) {
                let last = text == "notice";
                received.push(text);
                if last {
                    break;
                }
            }
            received
        });
        output.stop_forwarding();
        output.flush();
        assert!(tx.send(JobEvent::Output("notice".into())).is_ok());
        assert_eq!(
            consumer.join().ok(),
            Some(vec!["first".into(), "pending".into(), "notice".into()])
        );
        assert_eq!(waiting.join().ok(), Some(Forwarded::Sent));
    }

    #[cfg(unix)]
    #[test]
    fn a_background_child_does_not_write_into_the_next_step() {
        let job = run_steps(
            vec![
                (None, sh("(sleep 0.6; echo late) &")),
                (None, sh("sleep 1.2; echo next")),
            ],
            None,
            &egui::Context::default(),
        );
        let (status, output) = finish(&job, std::time::Duration::from_secs(10));
        assert!(status.success(), "{status}");
        assert!(output.contains("next"), "{output}");
        assert!(!output.contains("late"), "{output}");
    }

    #[cfg(unix)]
    #[test]
    fn stopping_a_task_lets_it_clean_up_first() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        // The handler takes a moment, like a dev server closing its connections.
        let marker = temp.path().join("cleaned");
        let script = format!(
            "trap 'sleep 0.3; echo yes > \"{}\"; exit 0' TERM; echo ready; while :; do sleep 0.1; done",
            marker.display()
        );
        let job = run_steps(vec![(None, sh(&script))], None, &egui::Context::default());
        let ready = job.events.recv_timeout(std::time::Duration::from_secs(5));
        assert!(matches!(ready, Ok(JobEvent::Output(text)) if text.contains("ready")));
        let _ = job.cancel.send(());
        let (status, _) = finish(&job, std::time::Duration::from_secs(10));
        assert_eq!(status, JobResult::Stopped);
        assert!(marker.exists(), "the task got no time to handle SIGTERM");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn stopping_a_task_kills_children_that_ignore_sigterm() {
        let job = run_steps(
            vec![(None, sh("trap '' TERM; sleep 30 & echo $!; wait"))],
            None,
            &egui::Context::default(),
        );
        let first = job.events.recv_timeout(std::time::Duration::from_secs(5));
        let Ok(JobEvent::Output(pid)) = first else {
            panic!("no pid printed");
        };
        let pid = pid.trim().to_owned();
        assert!(running(&pid), "sleep {pid} did not start");
        let _ = job.cancel.send(());
        let (status, _) = finish(&job, std::time::Duration::from_secs(10));
        assert_eq!(status, JobResult::Stopped);
        let gone = wait_until(std::time::Duration::from_secs(5), || !running(&pid));
        if !gone {
            let _ = Command::new("kill").args(["-KILL", &pid]).status();
        }
        assert!(gone, "sleep {pid} outlived the stopped task");
    }
}
