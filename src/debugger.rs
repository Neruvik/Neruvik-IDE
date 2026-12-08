//! The debugger: a Debug Adapter Protocol client. Breakpoints are set in the gutter,
//! F5 starts the program under the adapter, and when it stops Neruvik shows the call stack
//! and the variables, steps, and goes on. Python runs under debugpy; Rust, C and C++
//! under lldb-dap or gdb (`gdb -i dap`); `debug_adapter` in `.neruvik/config.json` names
//! any other adapter.

use crate::{name, workspace, App, Context, Path, PathBuf};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{self, BufReader, Write as _},
    process::{Child, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
};

/// One adapter process and the messages it sends.
struct Client {
    child: Child,
    input: mpsc::SyncSender<String>,
    messages: Receiver<Value>,
    seq: i64,
}

impl Client {
    fn start(root: &Path, command: &[String], ctx: &Context) -> io::Result<Self> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| io::Error::other("Brak polecenia adaptera"))?;
        let mut child = workspace::tool(program)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Brak stdin"))?;
        let mut reader = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Brak stdout"))?,
        );
        let (tx, messages) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(message) = crate::language::read_message(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
                repaint.request_repaint();
            }
            repaint.request_repaint();
        });
        let (input, writes) = mpsc::sync_channel::<String>(64);
        std::thread::spawn(move || {
            while let Ok(body) = writes.recv() {
                if write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len())
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            messages,
            seq: 0,
        })
    }

    fn request(&mut self, command: &str, arguments: &Value) -> i64 {
        self.seq += 1;
        let message =
            json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments});
        let _ = self.input.try_send(message.to_string());
        self.seq
    }

    /// Refuse a request from the adapter, such as `runInTerminal`.
    fn refuse(&mut self, request: &Value) {
        self.seq += 1;
        let message = json!({"seq": self.seq, "type": "response", "request_seq": request["seq"],
            "command": request["command"], "success": false, "message": "Neruvik tego nie obsługuje"});
        let _ = self.input.try_send(message.to_string());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Starting,
    Running,
    Stopped { thread: i64, reason: String },
    Ended(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct StackFrame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// From 1, as the adapter counts.
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub kind: String,
    /// Children to ask for, 0 when there are none.
    pub reference: i64,
    pub depth: usize,
    pub expanded: bool,
}

enum Pending {
    Initialize,
    Launch,
    StackTrace,
    Scopes,
    /// The row whose children these are; `None` for a scope's variables at the top.
    Variables(Option<usize>),
    Other,
}

pub struct Session {
    client: Client,
    pending: HashMap<i64, Pending>,
    launch: Value,
    pub state: State,
    pub frames: Vec<StackFrame>,
    pub frame: usize,
    pub variables: Vec<Variable>,
    pub output: String,
    /// The program, for the panel.
    pub program: String,
}

/// Breakpoints, the session, and the build that comes before a native one.
#[derive(Default)]
pub struct Debugger {
    pub session: Option<Session>,
    /// Lines from 0 by file, relative to the project.
    pub breakpoints: BTreeMap<PathBuf, BTreeSet<usize>>,
    build: Option<Receiver<Result<PathBuf, String>>>,
    pub building: bool,
    pub error: Option<String>,
}

impl Debugger {
    pub fn active(&self) -> bool {
        self.building
            || self
                .session
                .as_ref()
                .is_some_and(|session| !matches!(session.state, State::Ended(_)))
    }

    /// The breakpoint lines of a file.
    pub fn lines(&self, path: &Path) -> Vec<usize> {
        self.breakpoints
            .get(path)
            .map_or_else(Vec::new, |lines| lines.iter().copied().collect())
    }

    /// The line, from 0, where the program stopped in this file.
    pub fn stopped_at(&self, root: &Path, path: &Path) -> Option<usize> {
        let session = self.session.as_ref()?;
        if !matches!(session.state, State::Stopped { .. }) {
            return None;
        }
        let frame = session.frames.get(session.frame)?;
        let full = root.join(path);
        let same = frame.path.as_ref().is_some_and(|stopped| {
            stopped == &full || dunce::canonicalize(stopped).ok() == dunce::canonicalize(&full).ok()
        });
        same.then(|| frame.line.saturating_sub(1))
    }
}

/// What kind of program the debugger starts.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A Python file, run by debugpy.
    Python(PathBuf),
    /// The project's binary, built first.
    Native,
}

/// The adapter command for a target, from the project's setting or what is installed.
pub fn adapter(target: &Target, custom: &[String]) -> Result<Vec<String>, String> {
    if !custom.is_empty() {
        return Ok(custom.to_vec());
    }
    match target {
        Target::Python(_) => {
            let python = if cfg!(windows) { "python" } else { "python3" };
            Ok(vec![python.into(), "-m".into(), "debugpy.adapter".into()])
        }
        Target::Native => {
            for program in ["lldb-dap", "lldb-vscode"] {
                if workspace::locate(program).is_some() {
                    return Ok(vec![program.into()]);
                }
            }
            if workspace::locate("gdb").is_some() {
                return Ok(vec!["gdb".into(), "-i".into(), "dap".into()]);
            }
            Err("Do debugowania Rust/C/C++ zainstaluj lldb-dap (z LLVM) albo gdb 14+ (gdb -i dap), \
albo wskaż adapter w .neruvik/config.json jako \"debug_adapter\"."
                .into())
        }
    }
}

/// The launch arguments for a target.
pub fn launch_arguments(target: &Target, program: &Path, root: &Path) -> Value {
    match target {
        Target::Python(_) => json!({
            "type": "python", "request": "launch", "name": "Neruvik",
            "program": program, "cwd": root, "console": "internalConsole",
            "justMyCode": true, "stopOnEntry": false,
        }),
        Target::Native => json!({
            "name": "Neruvik", "program": program, "cwd": root, "args": [], "stopOnEntry": false,
        }),
    }
}

/// The executable a `cargo build --message-format=json` produced, the package's binary.
pub fn cargo_binary(output: &str) -> Option<PathBuf> {
    output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact")
        .filter(|message| {
            message["target"]["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"))
        })
        .filter_map(|message| message["executable"].as_str().map(PathBuf::from))
        .next_back()
}

impl Session {
    fn start(root: &Path, command: &[String], launch: Value, ctx: &Context) -> io::Result<Self> {
        let mut client = Client::start(root, command, ctx)?;
        let mut pending = HashMap::new();
        let id = client.request(
            "initialize",
            &json!({"clientID": "neruvik", "clientName": "Neruvik", "adapterID": "neruvik",
                   "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
                   "supportsVariableType": true, "supportsRunInTerminalRequest": false,
                   "locale": "pl"}),
        );
        pending.insert(id, Pending::Initialize);
        let program = launch["program"]
            .as_str()
            .map_or_else(String::new, |path| name(Path::new(path)));
        Ok(Self {
            client,
            pending,
            launch,
            state: State::Starting,
            frames: Vec::new(),
            frame: 0,
            variables: Vec::new(),
            output: String::new(),
            program,
        })
    }

    fn send(&mut self, command: &str, arguments: &Value, pending: Pending) {
        let id = self.client.request(command, arguments);
        self.pending.insert(id, pending);
    }

    fn set_breakpoints(&mut self, file: &Path, lines: &[usize]) {
        let breakpoints: Vec<Value> = lines.iter().map(|line| json!({"line": line + 1})).collect();
        self.send(
            "setBreakpoints",
            &json!({"source": {"path": file, "name": name(file)}, "breakpoints": breakpoints}),
            Pending::Other,
        );
    }

    fn thread(&self) -> Option<i64> {
        match self.state {
            State::Stopped { thread, .. } => Some(thread),
            _ => None,
        }
    }

    /// Continue, step or pause the stopped thread.
    pub fn command(&mut self, command: &str) {
        let Some(thread) = self.thread().or((command == "pause").then_some(1)) else {
            return;
        };
        self.send(command, &json!({"threadId": thread}), Pending::Other);
        if command != "pause" {
            self.state = State::Running;
            self.frames.clear();
            self.forget_variables();
        }
    }

    /// Clear the variables, and drop the answers still on the way for rows that are gone.
    fn forget_variables(&mut self) {
        self.variables.clear();
        self.pending
            .retain(|_, pending| !matches!(pending, Pending::Scopes | Pending::Variables(_)));
    }

    pub fn stop(&mut self) {
        self.send(
            "disconnect",
            &json!({"terminateDebuggee": true}),
            Pending::Other,
        );
        self.state = State::Ended("Zatrzymano".into());
    }

    /// The scopes of the chosen frame.
    pub fn select_frame(&mut self, index: usize) {
        let Some(id) = self.frames.get(index).map(|frame| frame.id) else {
            return;
        };
        self.frame = index;
        self.forget_variables();
        self.send("scopes", &json!({"frameId": id}), Pending::Scopes);
    }

    /// Show or hide a variable's children.
    pub fn toggle(&mut self, index: usize) {
        let Some(row) = self.variables.get_mut(index) else {
            return;
        };
        if row.reference == 0 {
            return;
        }
        if row.expanded {
            row.expanded = false;
            let depth = row.depth;
            let end = self.variables[index + 1..]
                .iter()
                .position(|child| child.depth <= depth)
                .map_or(self.variables.len(), |at| index + 1 + at);
            self.variables.drain(index + 1..end);
        } else {
            row.expanded = true;
            let reference = row.reference;
            self.send(
                "variables",
                &json!({"variablesReference": reference}),
                Pending::Variables(Some(index)),
            );
        }
    }
}

/// What a message changed, for the app to follow up.
#[derive(Default)]
struct Handled {
    /// The adapter is configured: breakpoints go now.
    configure: bool,
    /// The program stopped at a new place: the editor shows it.
    stopped: bool,
}

fn handle(session: &mut Session, message: &Value) -> Handled {
    let mut handled = Handled::default();
    match message["type"].as_str() {
        Some("response") => {
            let id = message["request_seq"].as_i64().unwrap_or(-1);
            let pending = session.pending.remove(&id).unwrap_or(Pending::Other);
            if message["success"] == false {
                if matches!(pending, Pending::Launch | Pending::Initialize) {
                    session.state = State::Ended(format!(
                        "Adapter odmówił uruchomienia: {}",
                        message["message"]
                            .as_str()
                            .or(message["body"]["error"]["format"].as_str())
                            .unwrap_or("bez opisu")
                    ));
                }
                return handled;
            }
            response(session, &pending, &message["body"], &mut handled);
        }
        Some("event") => event(session, message, &mut handled),
        Some("request") => session.client.refuse(message),
        _ => {}
    }
    handled
}

fn response(session: &mut Session, pending: &Pending, body: &Value, handled: &mut Handled) {
    match pending {
        Pending::Initialize => {
            let launch = session.launch.clone();
            session.send("launch", &launch, Pending::Launch);
        }
        Pending::StackTrace => {
            session.frames = body["stackFrames"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|frame| StackFrame {
                    id: frame["id"].as_i64().unwrap_or(0),
                    name: frame["name"].as_str().unwrap_or("?").to_owned(),
                    path: frame["source"]["path"].as_str().map(PathBuf::from),
                    line: usize::try_from(frame["line"].as_u64().unwrap_or(0)).unwrap_or(0),
                })
                .collect();
            // The first frame with a source file of the program, not a library's.
            session.frame = session
                .frames
                .iter()
                .position(|frame| frame.path.is_some())
                .unwrap_or(0);
            session.select_frame(session.frame);
            handled.stopped = true;
        }
        Pending::Scopes => {
            let scopes: Vec<&Value> = body["scopes"].as_array().into_iter().flatten().collect();
            for (index, scope) in scopes.iter().enumerate() {
                session.variables.push(Variable {
                    name: scope["name"].as_str().unwrap_or("?").to_owned(),
                    value: String::new(),
                    kind: "scope".into(),
                    reference: scope["variablesReference"].as_i64().unwrap_or(0),
                    depth: 0,
                    expanded: false,
                });
                // The first cheap scope, usually Locals, opens by itself.
                if index == 0 && scope["expensive"] != true {
                    let last = session.variables.len() - 1;
                    session.toggle(last);
                }
            }
        }
        &Pending::Variables(parent) => {
            // The parent row may be gone, if it was folded meanwhile.
            let depth = match parent {
                None => 0,
                Some(index) => match session.variables.get(index) {
                    Some(row) if row.expanded => row.depth + 1,
                    _ => return,
                },
            };
            let rows = body["variables"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|variable| Variable {
                    name: variable["name"].as_str().unwrap_or("?").to_owned(),
                    value: variable["value"].as_str().unwrap_or_default().to_owned(),
                    kind: variable["type"].as_str().unwrap_or_default().to_owned(),
                    reference: variable["variablesReference"].as_i64().unwrap_or(0),
                    depth,
                    expanded: false,
                });
            let at = parent.map_or(session.variables.len(), |index| index + 1);
            let rows: Vec<Variable> = rows.collect();
            session.variables.splice(at..at, rows);
        }
        Pending::Launch | Pending::Other => {}
    }
}

fn event(session: &mut Session, message: &Value, handled: &mut Handled) {
    let body = &message["body"];
    match message["event"].as_str() {
        Some("initialized") => handled.configure = true,
        Some("stopped") => {
            let thread = body["threadId"].as_i64().unwrap_or(1);
            session.state = State::Stopped {
                thread,
                reason: body["reason"].as_str().unwrap_or("pause").to_owned(),
            };
            session.send(
                "stackTrace",
                &json!({"threadId": thread, "startFrame": 0, "levels": 50}),
                Pending::StackTrace,
            );
        }
        Some("continued") => {
            session.state = State::Running;
            session.frames.clear();
            session.forget_variables();
        }
        Some("output") if body["category"] != "telemetry" => {
            session
                .output
                .push_str(body["output"].as_str().unwrap_or_default());
            if session.output.len() > 100_000 {
                let cut = session.output.len() - 80_000;
                let cut = (cut..session.output.len())
                    .find(|at| session.output.is_char_boundary(*at))
                    .unwrap_or(0);
                session.output.drain(..cut);
            }
        }
        Some("terminated") => session.state = State::Ended("Program zakończył działanie".into()),
        Some("exited") => {
            session.state = State::Ended(format!(
                "Program zakończył działanie (kod {})",
                body["exitCode"].as_i64().unwrap_or(0)
            ));
        }
        _ => {}
    }
}

impl App {
    /// Set or clear a breakpoint; a running session learns of it at once.
    pub(super) fn toggle_breakpoint(&mut self, path: &Path, line: usize) {
        let lines = self
            .debugger
            .breakpoints
            .entry(path.to_path_buf())
            .or_default();
        if !lines.remove(&line) {
            lines.insert(line);
        }
        let lines: Vec<usize> = lines.iter().copied().collect();
        if let (Some(session), Some(root)) = (
            self.debugger.session.as_mut(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) {
            if matches!(session.state, State::Running | State::Stopped { .. }) {
                session.set_breakpoints(&root.join(path), &lines);
            }
        }
    }

    /// F5: continue a stopped program, or start one: the active Python file, or the
    /// project's binary after a build.
    pub(super) fn start_debugging(&mut self, ctx: &Context) {
        if let Some(session) = &mut self.debugger.session {
            if matches!(session.state, State::Stopped { .. }) {
                session.command("continue");
                return;
            }
            if !matches!(session.state, State::Ended(_)) {
                return;
            }
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        self.dock = Some(crate::Dock::Debug);
        self.debugger.error = None;
        let active = self.active.map(|index| self.tabs[index].relative.clone());
        let target = match active {
            Some(path) if path.extension().is_some_and(|ext| ext == "py") => Target::Python(path),
            _ if root.join("Cargo.toml").is_file() => Target::Native,
            Some(path) if path.extension().is_some_and(|ext| ext == "go") => {
                self.debugger.error = Some(
                    "Go: Neruvik nie obsługuje jeszcze Delve (dlv dap łączy się tylko przez TCP)."
                        .into(),
                );
                return;
            }
            _ => {
                self.debugger.error = Some(
                    "Otwórz plik Pythona albo projekt Rust (Cargo.toml), żeby go debugować.".into(),
                );
                return;
            }
        };
        match target {
            Target::Python(ref path) => self.launch_debugger(&target, &root.join(path), ctx),
            Target::Native => {
                let (sender, receiver) = mpsc::channel();
                let repaint = ctx.clone();
                std::thread::spawn(move || {
                    let output = workspace::tool("cargo")
                        .args(["build", "--message-format=json-render-diagnostics"])
                        .current_dir(&root)
                        .stdin(Stdio::null())
                        .stderr(Stdio::piped())
                        .output();
                    let result = match output {
                        Ok(output) if output.status.success() => cargo_binary(
                            &String::from_utf8_lossy(&output.stdout),
                        )
                        .ok_or_else(|| {
                            "cargo build nie zbudował programu (bin) do uruchomienia.".to_owned()
                        }),
                        Ok(output) => Err(format!(
                            "Build nie przeszedł:\n{}",
                            String::from_utf8_lossy(&output.stderr)
                        )),
                        Err(error) => Err(format!("Nie można uruchomić cargo: {error}")),
                    };
                    let _ = sender.send(result);
                    repaint.request_repaint();
                });
                self.debugger.build = Some(receiver);
                self.debugger.building = true;
            }
        }
    }

    fn launch_debugger(&mut self, target: &Target, program: &Path, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let root = workspace.root().to_path_buf();
        let command = match adapter(target, &workspace.settings.debug_adapter) {
            Ok(command) => command,
            Err(error) => {
                self.debugger.error = Some(error);
                return;
            }
        };
        let launch = launch_arguments(target, program, &root);
        match Session::start(&root, &command, launch, ctx) {
            Ok(session) => self.debugger.session = Some(session),
            Err(error) => {
                self.debugger.error = Some(format!(
                    "Nie można uruchomić adaptera {}: {error}{}",
                    command.join(" "),
                    if matches!(target, Target::Python(_)) {
                        ". Zainstaluj debugpy: pip install debugpy"
                    } else {
                        ""
                    }
                ));
            }
        }
    }

    /// Follow the build and the adapter: configure, show where the program stopped.
    pub(super) fn poll_debugger(&mut self, ctx: &Context) {
        if let Some(build) = &self.debugger.build {
            match build.try_recv() {
                Ok(Ok(program)) => {
                    self.debugger.build = None;
                    self.debugger.building = false;
                    self.launch_debugger(&Target::Native, &program, ctx);
                }
                Ok(Err(error)) => {
                    self.debugger.build = None;
                    self.debugger.building = false;
                    self.debugger.error = Some(error);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.debugger.build = None;
                    self.debugger.building = false;
                }
            }
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Some(session) = &mut self.debugger.session else {
            return;
        };
        let mut stopped = false;
        loop {
            match session.client.messages.try_recv() {
                Ok(message) => {
                    let handled = handle(session, &message);
                    if handled.configure {
                        for (path, lines) in &self.debugger.breakpoints {
                            let lines: Vec<usize> = lines.iter().copied().collect();
                            session.set_breakpoints(&root.join(path), &lines);
                        }
                        session.send("configurationDone", &json!({}), Pending::Other);
                        session.state = State::Running;
                    }
                    stopped |= handled.stopped;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !matches!(session.state, State::Ended(_)) {
                        session.state = State::Ended("Adapter zakończył pracę".into());
                    }
                    break;
                }
            }
        }
        if stopped {
            self.show_frame();
        }
    }

    /// F10, F11, Shift+F11 while the program is stopped.
    pub(super) fn debug_step(&mut self, command: &str) {
        if let Some(session) = &mut self.debugger.session {
            session.command(command);
        }
    }

    /// Open the selected frame's file at its line.
    pub(super) fn show_frame(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Some(frame) = self
            .debugger
            .session
            .as_ref()
            .and_then(|session| session.frames.get(session.frame))
            .cloned()
        else {
            return;
        };
        let Some(path) = frame.path else {
            return;
        };
        let relative = path
            .strip_prefix(&root)
            .map(Path::to_path_buf)
            .or_else(|_| {
                dunce::canonicalize(&path).map(|full| {
                    full.strip_prefix(dunce::canonicalize(&root).unwrap_or_default())
                        .map(Path::to_path_buf)
                        .unwrap_or(full)
                })
            })
            .unwrap_or(path);
        self.open_at(
            &relative,
            crate::language::Position {
                line: frame.line.saturating_sub(1),
                character: 0,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_reports_the_binary_to_debug() {
        let output = concat!(
            r#"{"reason":"compiler-artifact","target":{"kind":["lib"]},"executable":null}"#,
            "\n",
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"]},"executable":"/p/target/debug/app"}"#,
            "\n",
            r#"{"reason":"build-finished","success":true}"#,
            "\n",
        );
        assert_eq!(
            cargo_binary(output),
            Some(PathBuf::from("/p/target/debug/app"))
        );
        assert_eq!(cargo_binary(""), None);
    }

    #[test]
    fn adapters_follow_the_target_and_the_setting() {
        let python = adapter(&Target::Python(PathBuf::from("a.py")), &[]).unwrap_or_default();
        assert_eq!(python[1..], ["-m", "debugpy.adapter"]);
        let custom = vec!["my-dap".to_owned(), "--stdio".to_owned()];
        assert_eq!(adapter(&Target::Native, &custom), Ok(custom.clone()));
    }

    #[test]
    fn breakpoints_toggle_per_file() {
        let mut debugger = Debugger::default();
        debugger
            .breakpoints
            .entry("a.py".into())
            .or_default()
            .insert(3);
        assert_eq!(debugger.lines(Path::new("a.py")), [3]);
        assert_eq!(debugger.lines(Path::new("b.py")), Vec::<usize>::new());
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    /// A minimal Debug Adapter Protocol server: it stops at the first breakpoint, shows
    /// one frame with one variable that has a child, and ends on continue.
    const ADAPTER: &str = r#"
import json, sys
seq = 0
def send(message):
    global seq
    seq += 1
    message["seq"] = seq
    body = json.dumps(message).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()
def read():
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(length))
breakpoint = None
program = None
while True:
    request = read()
    command = request["command"]
    arguments = request.get("arguments", {})
    body = {}
    if command == "launch":
        program = arguments["program"]
    if command == "setBreakpoints":
        breakpoint = arguments["breakpoints"][0]["line"] if arguments["breakpoints"] else None
        body = {"breakpoints": [{"verified": True, "line": b["line"]} for b in arguments["breakpoints"]]}
    if command == "stackTrace":
        body = {"stackFrames": [{"id": 7, "name": "main", "line": breakpoint, "column": 1, "source": {"path": program}}]}
    if command == "scopes":
        body = {"scopes": [{"name": "Locals", "variablesReference": 1, "expensive": False}]}
    if command == "variables":
        if arguments["variablesReference"] == 1:
            body = {"variables": [{"name": "point", "value": "Point", "type": "Point", "variablesReference": 2}]}
        else:
            body = {"variables": [{"name": "x", "value": "3", "type": "int", "variablesReference": 0}]}
    send({"type": "response", "request_seq": request["seq"], "command": command, "success": True, "body": body})
    if command == "initialize":
        send({"type": "event", "event": "initialized"})
    if command == "configurationDone":
        send({"type": "event", "event": "output", "body": {"category": "stdout", "output": "hello\n"}})
        send({"type": "event", "event": "stopped", "body": {"reason": "breakpoint", "threadId": 1}})
    if command == "continue":
        send({"type": "event", "event": "exited", "body": {"exitCode": 0}})
        send({"type": "event", "event": "terminated"})
    if command == "disconnect":
        sys.exit(0)
"#;

    fn wait(app: &mut App, ctx: &Context, done: impl Fn(&App) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            app.poll_debugger(ctx);
            if done(app) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    #[ignore = "uruchamia adapter DAP w Pythonie"]
    fn a_program_stops_at_a_breakpoint_shows_variables_and_ends() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = temp.path();
        fs::write(root.join("app.py"), "a = 1\nb = 2\nprint(a + b)\n")
            .map_err(|e| e.to_string())?;
        let adapter = root.join("adapter.py");
        fs::write(&adapter, ADAPTER).map_err(|e| e.to_string())?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        if let Some(workspace) = &mut app.workspace {
            workspace.settings.debug_adapter =
                vec!["python3".into(), adapter.display().to_string()];
        }
        app.open_tab(Path::new("app.py"));
        app.toggle_breakpoint(Path::new("app.py"), 1);
        app.start_debugging(&ctx);
        assert!(app.debugger.error.is_none(), "{:?}", app.debugger.error);
        let stopped = wait(&mut app, &ctx, |app| {
            app.debugger
                .session
                .as_ref()
                .is_some_and(|session| session.variables.iter().any(|row| row.name == "point"))
        });
        let session = app.debugger.session.as_ref().ok_or("no session")?;
        assert!(stopped, "{:?} {:?}", session.state, session.variables);
        assert!(matches!(&session.state, State::Stopped { reason, .. } if reason == "breakpoint"));
        assert_eq!(session.frames[0].line, 2);
        assert_eq!(session.output, "hello\n");
        assert_eq!(app.debugger.stopped_at(root, Path::new("app.py")), Some(1));
        let at = app.active.map(|index| app.tabs[index].relative.clone());
        assert_eq!(at.as_deref(), Some(Path::new("app.py")));
        // The variable's children open under it.
        let point = session
            .variables
            .iter()
            .position(|row| row.name == "point")
            .ok_or("no point")?;
        app.debugger
            .session
            .as_mut()
            .ok_or("no session")?
            .toggle(point);
        let opened = wait(&mut app, &ctx, |app| {
            app.debugger.session.as_ref().is_some_and(|session| {
                session
                    .variables
                    .get(point + 1)
                    .is_some_and(|row| row.name == "x" && row.depth == 2)
            })
        });
        assert!(
            opened,
            "{:?}",
            app.debugger.session.as_ref().map(|s| &s.variables)
        );
        app.start_debugging(&ctx);
        let ended = wait(&mut app, &ctx, |app| !app.debugger.active());
        let session = app.debugger.session.as_ref().ok_or("no session")?;
        assert!(ended, "{:?}", session.state);
        assert!(
            matches!(&session.state, State::Ended(why) if why.contains("zakończył")),
            "{:?}",
            session.state
        );
        Ok(())
    }
}
