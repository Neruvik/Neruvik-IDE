//! The debugger: a Debug Adapter Protocol client. Breakpoints are set in the gutter,
//! F5 starts the program under the adapter, and when it stops Neruvik shows the call stack
//! and the variables, steps, and goes on. Python runs under debugpy; Rust, C and C++
//! under lldb-dap or gdb (`gdb -i dap`); `debug_adapter` in `.neruvik/config.json` names
//! any other adapter for them. PHP runs under Xdebug, for which [`xdebug`] is the adapter.

mod adapters;
mod breakpoints;
#[cfg(test)]
mod by_port;
mod client;
mod dbgp;
pub(crate) mod plugins;
mod xdebug;
#[cfg(test)]
mod xdebug_from_outside;

pub use adapters::Adapter;
pub use breakpoints::{Breakpoint, Exceptions, Hits, Look};

use crate::{App, Context, Path, PathBuf, name, workspace};
use client::{Client, Tool};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    ops::Range,
    process::Stdio,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Instant,
};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Starting,
    Running,
    Stopped {
        thread: i64,
        reason: String,
        /// What went wrong, for an exception.
        about: String,
    },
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
    /// The number of what it is in.
    pub parent: i64,
    pub depth: usize,
    pub expanded: bool,
    /// The names on the way to it. No two rows have the same.
    pub place: String,
    /// It had another value when the program stopped before.
    pub changed: bool,
    /// The expression that stands for it, when the adapter says it.
    pub expression: Option<String>,
    /// The value is why there is none.
    pub failed: bool,
}

/// The place of the group with the watched expressions.
const WATCHED: &str = "watched";
/// Where Xdebug connects by itself.
const XDEBUG_PORT: u16 = 9003;

impl Variable {
    /// A group such as the locals, which has no value.
    pub fn is_scope(&self) -> bool {
        self.depth == 0
    }

    /// The group of the watched expressions.
    pub fn is_watched(&self) -> bool {
        self.place == WATCHED
    }

    /// A watched expression, and not something in its value.
    pub fn is_watch(&self) -> bool {
        self.depth == 1 && self.place.starts_with(WATCHED)
    }

    /// A group without its rows.
    fn scope(name: String, place: String, reference: i64) -> Self {
        Self {
            name,
            value: String::new(),
            kind: "scope".into(),
            reference,
            parent: 0,
            depth: 0,
            expanded: false,
            place,
            changed: false,
            expression: None,
            failed: false,
        }
    }
}

/// The function that a value was seen in, and the place of the variable.
type Seen = (String, String);

/// What is kept of the variables while the program goes on.
#[derive(Default)]
struct Memory {
    /// The values of this stop, and those of the one before.
    now: HashMap<Seen, String>,
    before: HashMap<Seen, String>,
    /// What the person opened and folded.
    opened: HashSet<String>,
    folded: HashSet<String>,
}

enum Pending {
    Initialize,
    Launch,
    StackTrace,
    Scopes,
    /// The place of the row whose children these are.
    Variables(String),
    /// A new value for a variable.
    Change,
    /// The value of the watched expression at a place.
    Watch(String),
    /// The value of an expression that was written below the output.
    Ask,
    Other,
}

pub struct Session {
    client: Client,
    pending: HashMap<i64, Pending>,
    launch: Value,
    root: PathBuf,
    memory: Memory,
    /// When it started or went on.
    pub since: Instant,
    pub state: State,
    pub frames: Vec<StackFrame>,
    pub frame: usize,
    pub variables: Vec<Variable>,
    pub output: String,
    /// The parts of the output that the program did not write, such as the text of a breakpoint.
    pub notes: Vec<Range<usize>>,
    /// The port where it waits for one program after another.
    pub listens: Option<u16>,
    watches: Vec<String>,
    /// The program, for the panel.
    pub program: String,
    /// What the adapter said that it can do.
    capabilities: Value,
    dialect: breakpoints::Dialect,
    /// What the adapter built is here. It goes after the adapter.
    _scratch: Option<tempfile::TempDir>,
    /// The variable whose value is being changed.
    pub edit: Option<ValueEdit>,
}

/// A new value while it is typed.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueEdit {
    /// The place of the variable.
    pub place: String,
    pub text: String,
    /// Why the value was not taken.
    pub error: Option<String>,
    /// It was opened just now, and gets the keyboard.
    pub fresh: bool,
}

/// A watched expression while it is typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewWatch {
    /// The one that it takes the place of.
    pub old: Option<String>,
    pub text: String,
    /// It was opened just now, and gets the keyboard.
    pub fresh: bool,
}

/// An expression to calculate once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub text: String,
    past: Vec<String>,
    /// How far back in them the arrow keys went.
    back: usize,
}

impl Question {
    /// Goes to an older one, or to a newer one.
    pub fn walk(&mut self, older: bool) {
        self.back = if older {
            (self.back + 1).min(self.past.len())
        } else {
            self.back.saturating_sub(1)
        };
        let text = self.past.len().checked_sub(self.back);
        self.text = text
            .and_then(|at| self.past.get(at))
            .cloned()
            .unwrap_or_default();
    }

    /// Takes what was written.
    pub fn send(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.text).trim().to_owned();
        self.back = 0;
        if text.is_empty() {
            return None;
        }
        self.past.retain(|past| *past != text);
        self.past.push(text.clone());
        Some(text)
    }
}

/// What F5 waits for.
enum Preparing {
    /// Which debuggers the plugins have.
    List,
    File(Asked),
}

/// A plugin says how to start a file.
struct Asked {
    file: PathBuf,
    answer: Receiver<Result<plugins::Prepared, String>>,
    cancel: crate::run_targets::Cancel,
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

/// Breakpoints, the session, and the build that comes before a native one.
#[derive(Default)]
pub struct Debugger {
    pub session: Option<Session>,
    /// Lines from 0 by file, relative to the project.
    pub breakpoints: BTreeMap<PathBuf, breakpoints::Lines>,
    pub exceptions: Exceptions,
    /// The settings of a breakpoint that are open.
    pub settings: Option<crate::ui::breakpoint::Settings>,
    /// A class of exceptions while it is typed.
    pub new_class: Option<String>,
    /// The expressions whose values are shown at each stop.
    pub watches: Vec<String>,
    /// One of them while it is typed.
    pub new_watch: Option<NewWatch>,
    /// The field below the output, and what was written there before.
    pub question: Question,
    /// The breakpoints are shown in place of the call stack.
    pub lists_breakpoints: bool,
    build: Option<Receiver<Result<PathBuf, String>>>,
    pub building: bool,
    /// The debuggers of plugins.
    pub(crate) known: plugins::Known,
    preparing: Option<Preparing>,
    pub error: Option<String>,
    /// The frames from outside of the project are shown.
    pub outside: bool,
    /// The lines with breakpoints of files that are not open, as the panel shows them.
    pub texts: HashMap<PathBuf, Vec<String>>,
}

impl Debugger {
    pub fn active(&self) -> bool {
        self.building
            || self.is_preparing()
            || self
                .session
                .as_ref()
                .is_some_and(|session| !matches!(session.state, State::Ended(_)))
    }

    /// Plugins are asked before the program starts.
    pub fn is_preparing(&self) -> bool {
        self.preparing.is_some()
    }

    pub fn stop_preparing(&mut self) {
        self.preparing = None;
    }

    /// The breakpoint lines of a file.
    pub fn lines(&self, path: &Path) -> Vec<usize> {
        self.breakpoints
            .get(path)
            .map_or_else(Vec::new, |lines| lines.keys().copied().collect())
    }

    pub fn breakpoint(&self, path: &Path, line: usize) -> Option<&Breakpoint> {
        self.breakpoints.get(path)?.get(&line)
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
    /// A PHP file, run by PHP with Xdebug.
    Php(PathBuf),
    /// A file of another language, with the adapter for it in the settings.
    Other(PathBuf, Box<Adapter>),
    /// A file with the debugger of a plugin.
    Plugin(PathBuf, plugins::Found),
}

/// The adapter command for a target, from the project's setting or what is installed.
pub fn adapter(target: &Target, custom: &[String]) -> Result<Vec<String>, String> {
    if let Target::Other(_, adapter) = target {
        return Ok(adapter.command.clone());
    }
    if !custom.is_empty() && !matches!(target, Target::Php(_)) {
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
            Err(t!("debugger.error.no_adapter").into_owned())
        }
        // A part of the editor.
        Target::Php(_) | Target::Other(..) | Target::Plugin(..) => Ok(Vec::new()),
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
        Target::Other(_, adapter) => adapter.launch(program, root),
        Target::Native | Target::Php(_) | Target::Plugin(..) => json!({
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
    fn start(
        root: &Path,
        tool: &Tool,
        launch: Value,
        remote: xdebug::Remote,
        ctx: &Context,
    ) -> io::Result<Self> {
        let mut client = if tool.command.is_empty() {
            xdebug::client(root, ctx, remote)
        } else {
            Client::start(root, tool, ctx)?
        };
        let mut pending = HashMap::new();
        let id = client.request(
            "initialize",
            &json!({"clientID": "neruvik", "clientName": "Neruvik", "adapterID": "neruvik",
                   "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
                   "supportsVariableType": true, "supportsRunInTerminalRequest": false,
                   "locale": "pl"}),
        );
        pending.insert(id, Pending::Initialize);
        Ok(Self::new(root, client, pending, launch))
    }

    fn new(root: &Path, client: Client, pending: HashMap<i64, Pending>, launch: Value) -> Self {
        let program = launch["program"]
            .as_str()
            .map_or_else(String::new, |path| name(Path::new(path)));
        let port = launch["port"].as_u64();
        Self {
            client,
            pending,
            launch,
            root: root.to_path_buf(),
            memory: Memory::default(),
            since: Instant::now(),
            state: State::Starting,
            frames: Vec::new(),
            frame: 0,
            variables: Vec::new(),
            output: String::new(),
            notes: Vec::new(),
            listens: port.and_then(|port| port.try_into().ok()),
            watches: Vec::new(),
            program,
            capabilities: Value::Null,
            dialect: breakpoints::Dialect::default(),
            _scratch: None,
            edit: None,
        }
    }

    fn send(&mut self, command: &str, arguments: &Value, pending: Pending) {
        let id = self.client.request(command, arguments);
        self.pending.insert(id, pending);
    }

    fn set_breakpoints(&mut self, file: &Path, lines: &breakpoints::Lines) {
        let breakpoints = breakpoints::request(lines, &file.to_string_lossy(), self.dialect);
        self.send(
            "setBreakpoints",
            &json!({"source": {"path": file, "name": name(file)}, "breakpoints": breakpoints}),
            Pending::Other,
        );
    }

    fn set_exceptions(&mut self, exceptions: &Exceptions) {
        if let Some(wanted) = exceptions.request(&self.capabilities) {
            self.send("setExceptionBreakpoints", &wanted, Pending::Other);
        }
    }

    /// A running program can be paused.
    pub fn pauses(&self) -> bool {
        self.capabilities["supportsPauseRequest"] != false
    }

    pub fn is_php(&self) -> bool {
        self.capabilities["language"] == "php"
    }

    /// Whether the value of a row can be changed.
    pub fn can_change(&self, row: &Variable) -> bool {
        self.capabilities["supportsSetVariable"] == true && row.depth > 0 && row.parent != 0
    }

    /// Opens a row for a new value.
    pub fn edit(&mut self, index: usize) {
        let row = self.variables.get(index).cloned();
        let Some(row) = row.filter(|row| self.can_change(row)) else {
            return;
        };
        let text = if self.is_php() {
            php_value(&row)
        } else {
            row.value
        };
        self.edit = Some(ValueEdit {
            place: row.place,
            text,
            error: None,
            fresh: true,
        });
    }

    /// Asks the adapter to take the new value.
    pub fn change(&mut self) {
        let Some(edit) = &self.edit else {
            return;
        };
        let Some(row) = self.variables.iter().find(|row| row.place == edit.place) else {
            self.edit = None;
            return;
        };
        let arguments = json!({"variablesReference": row.parent, "name": row.name,
            "value": edit.text});
        self.send("setVariable", &arguments, Pending::Change);
    }

    /// Shows the values of other expressions.
    fn watch(&mut self, watches: &[String]) {
        watches.clone_into(&mut self.watches);
        if matches!(self.state, State::Stopped { .. }) {
            self.select_frame(self.frame);
        }
    }

    /// Asks for the value of an expression in the chosen frame.
    fn evaluate(&mut self, expression: &str, pending: Pending) {
        let Some(frame) = self.frames.get(self.frame).map(|frame| frame.id) else {
            return;
        };
        // For gdb all else are its own commands.
        let once = matches!(pending, Pending::Ask) && self.dialect != breakpoints::Dialect::Native;
        let context = if once { "repl" } else { "watch" };
        let arguments = json!({"expression": expression, "frameId": frame, "context": context});
        self.send("evaluate", &arguments, pending);
    }

    /// Calculates an expression, and writes it and its value to the output.
    pub fn ask(&mut self, expression: &str) {
        if matches!(self.state, State::Stopped { .. }) {
            self.write(&format!("> {expression}\n"), false);
            self.evaluate(expression, Pending::Ask);
        }
    }

    /// Adds to the output. A note is not from the program.
    fn write(&mut self, text: &str, note: bool) {
        let start = self.output.len();
        self.output.push_str(text);
        if note {
            self.notes.push(start..self.output.len());
        }
        if self.output.len() > 100_000 {
            let cut = self.output.len() - 80_000;
            let cut = (cut..self.output.len()).find(|at| self.output.is_char_boundary(*at));
            let cut = cut.unwrap_or(0);
            self.output.drain(..cut);
            self.notes.retain(|note| note.end > cut);
            for note in &mut self.notes {
                *note = note.start.saturating_sub(cut)..note.end - cut;
            }
        }
    }

    /// The watched expressions below their group, whose values come later.
    fn show_watches(&mut self) {
        let Some(at) = self.variables.iter().position(Variable::is_watched) else {
            return;
        };
        self.variables[at].expanded = true;
        let watches = self.watches.clone();
        for (index, watch) in watches.into_iter().enumerate() {
            let place = format!("{WATCHED}\n{watch}");
            let row = Variable {
                depth: 1,
                kind: String::new(),
                expression: Some(watch.clone()),
                ..Variable::scope(watch.clone(), place.clone(), 0)
            };
            self.variables.insert(at + 1 + index, row);
            self.evaluate(&watch, Pending::Watch(place));
        }
    }

    /// The value of a watched expression, or why there is none.
    fn watched(&mut self, place: &str, value: Result<&Value, String>) {
        let function = self.function();
        let Some(index) = self.variables.iter().position(|row| row.place == place) else {
            return;
        };
        let row = &mut self.variables[index];
        match value {
            Ok(body) => {
                row.value = body["result"].as_str().unwrap_or_default().to_owned();
                row.kind = body["type"].as_str().unwrap_or_default().to_owned();
                row.reference = body["variablesReference"].as_i64().unwrap_or(0);
                let seen = (function, place.to_owned());
                let before = self.memory.before.get(&seen);
                row.changed = before.is_some_and(|before| *before != row.value);
                self.memory.now.insert(seen, row.value.clone());
                if row.reference != 0 && self.memory.opened.contains(place) {
                    self.toggle(index);
                }
            }
            Err(reason) => {
                row.value = reason;
                row.failed = true;
            }
        }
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
            self.go_on();
        }
    }

    /// The program runs again. Its values are kept, to compare them with those of the next stop.
    fn go_on(&mut self) {
        if matches!(self.state, State::Stopped { .. }) {
            self.memory.before = std::mem::take(&mut self.memory.now);
        }
        self.state = State::Running;
        self.since = Instant::now();
        self.frames.clear();
        // The call stack of the last stop can still be on its way.
        self.pending
            .retain(|_, pending| !matches!(pending, Pending::StackTrace));
        self.forget_variables();
    }

    /// Whether a frame is in a file of the project, and not in a library.
    pub fn is_own(&self, frame: &StackFrame) -> bool {
        frame.path.as_ref().is_some_and(|path| {
            path.starts_with(&self.root)
                || dunce::canonicalize(&self.root).is_ok_and(|root| path.starts_with(root))
        })
    }

    /// The function of the chosen frame.
    fn function(&self) -> String {
        let frame = self.frames.get(self.frame);
        frame.map_or_else(String::new, |frame| frame.name.clone())
    }

    /// Clear the variables, and drop the answers still on the way for rows that are gone.
    fn forget_variables(&mut self) {
        self.edit = None;
        self.variables.clear();
        self.pending.retain(|_, pending| !{
            matches!(
                pending,
                Pending::Scopes | Pending::Variables(_) | Pending::Watch(_)
            )
        });
    }

    pub fn stop(&mut self) {
        self.send(
            "disconnect",
            &json!({"terminateDebuggee": true}),
            Pending::Other,
        );
        self.state = State::Ended(t!("debugger.stopped").into_owned());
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

    /// Show or hide a variable's children, also at the next stop.
    pub fn press(&mut self, index: usize) {
        let Some(row) = self.variables.get(index).filter(|row| row.reference != 0) else {
            return;
        };
        let (place, memory) = (row.place.clone(), &mut self.memory);
        let (from, to) = if row.expanded {
            (&mut memory.opened, &mut memory.folded)
        } else {
            (&mut memory.folded, &mut memory.opened)
        };
        from.remove(&place);
        to.insert(place);
        self.toggle(index);
    }

    /// Show or hide a variable's children.
    fn toggle(&mut self, index: usize) {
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
        } else if row.is_watched() {
            self.show_watches();
        } else {
            row.expanded = true;
            let (reference, place) = (row.reference, row.place.clone());
            self.send(
                "variables",
                &json!({"variablesReference": reference}),
                Pending::Variables(place),
            );
        }
    }
}

/// The value of a row as PHP code. Empty for one that is not simple or not whole.
fn php_value(row: &Variable) -> String {
    match row.kind.as_str() {
        "string" => {
            let value = row.value.strip_prefix('"');
            let value = value.and_then(|value| value.strip_suffix('"'));
            let Some(value) = value.filter(|value| !value.ends_with('\u{2026}')) else {
                return String::new();
            };
            // Nothing in single quotes stands for something else.
            let value = value.replace('\\', "\\\\").replace('\'', "\\'");
            format!("'{value}'")
        }
        "int" | "float" | "bool" | "null" => row.value.clone(),
        _ => String::new(),
    }
}

/// What a message changed, for the app to follow up.
#[derive(Default)]
struct Handled {
    /// The adapter is configured: breakpoints go now.
    configure: bool,
    /// The program stopped at a new place: the editor shows it.
    stopped: bool,
    /// Why the adapter did not start the program.
    refused: Option<String>,
}

fn handle(session: &mut Session, message: &Value) -> Handled {
    let mut handled = Handled::default();
    match message["type"].as_str() {
        Some("response") => {
            let id = message["request_seq"].as_i64().unwrap_or(-1);
            let pending = session.pending.remove(&id).unwrap_or(Pending::Other);
            if message["success"] == false {
                let reason = message["message"]
                    .as_str()
                    .or(message["body"]["error"]["format"].as_str())
                    .map_or_else(|| t!("debugger.error.no_description"), Into::into);
                if let Pending::Watch(place) = &pending {
                    session.watched(place, Err(reason.into_owned()));
                } else if matches!(pending, Pending::Ask) {
                    session.write(&format!("{reason}\n"), true);
                } else if let (Pending::Change, Some(edit)) = (&pending, &mut session.edit) {
                    edit.error = Some(reason.into_owned());
                    edit.fresh = true;
                } else if matches!(pending, Pending::Launch | Pending::Initialize) {
                    handled.refused = Some(if message["body"]["whole"] == true {
                        reason.into_owned()
                    } else {
                        t!("debugger.error.refused", reason = reason).into_owned()
                    });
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
            session.capabilities = body.clone();
            let launch = session.launch.clone();
            let how = if session.listens.is_some() || launch["request"] == "attach" {
                "attach"
            } else {
                "launch"
            };
            session.send(how, &launch, Pending::Launch);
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
            let frames = session.frames.iter();
            let own = frames.clone().position(|frame| session.is_own(frame));
            let known = || frames.clone().position(|frame| frame.path.is_some());
            session.frame = own.or_else(known).unwrap_or(0);
            session.select_frame(session.frame);
            handled.stopped = true;
        }
        Pending::Scopes => {
            let title = t!("debug_panel.watched").into_owned();
            let group = Variable::scope(title, WATCHED.to_owned(), -1);
            session.variables.push(group);
            if !session.memory.folded.contains(WATCHED) {
                session.show_watches();
            }
            let scopes: Vec<&Value> = body["scopes"].as_array().into_iter().flatten().collect();
            for (index, scope) in scopes.iter().enumerate() {
                let name = scope["name"].as_str().unwrap_or("?").to_owned();
                let place = format!("{index} {name}");
                let memory = &session.memory;
                // The first cheap scope, usually Locals, opens by itself.
                let first = index == 0 && scope["expensive"] != true;
                let open =
                    memory.opened.contains(&place) || first && !memory.folded.contains(&place);
                let reference = scope["variablesReference"].as_i64().unwrap_or(0);
                let row = Variable::scope(name, place, reference);
                session.variables.push(row);
                if open {
                    let last = session.variables.len() - 1;
                    session.toggle(last);
                }
            }
        }
        Pending::Variables(place) => {
            let rows = body["variables"].as_array().into_iter().flatten();
            add_variables(session, place, rows);
        }
        // Another value can change others too.
        Pending::Change => session.select_frame(session.frame),
        Pending::Watch(place) => session.watched(place, Ok(body)),
        Pending::Ask => {
            let value = body["result"].as_str().unwrap_or_default();
            if !value.is_empty() {
                session.write(&format!("{}\n", value.trim_end()), true);
            }
            // It can have changed something.
            session.select_frame(session.frame);
        }
        Pending::Launch | Pending::Other => {}
    }
}

/// Puts the children below the row at `parent`, and opens those that were open before.
fn add_variables<'a>(
    session: &mut Session,
    parent: &str,
    children: impl Iterator<Item = &'a Value>,
) {
    // The parent row may be gone, if it was folded meanwhile.
    let mut rows = session.variables.iter();
    let Some(index) = rows.position(|row| row.place == parent && row.expanded) else {
        return;
    };
    let depth = session.variables[index].depth + 1;
    let after = session.variables.get(index + 1);
    if after.is_some_and(|row| row.depth == depth) {
        // It was opened twice, and the first answer is there.
        return;
    }
    let number = session.variables[index].reference;
    let function = session.function();
    let mut names: HashMap<&str, usize> = HashMap::new();
    let mut rows = Vec::new();
    for child in children {
        let name = child["name"].as_str().unwrap_or("?");
        let same = names.entry(name).or_default();
        *same += 1;
        // A name can be there twice, when a later variable hides another one.
        let place = format!("{parent}\n{name}#{same}");
        let value = child["value"].as_str().unwrap_or_default().to_owned();
        let seen = (function.clone(), place);
        let before = session.memory.before.get(&seen);
        let changed = before.is_some_and(|before| *before != value);
        session.memory.now.insert(seen.clone(), value.clone());
        rows.push(Variable {
            name: name.to_owned(),
            value,
            kind: child["type"].as_str().unwrap_or_default().to_owned(),
            reference: child["variablesReference"].as_i64().unwrap_or(0),
            parent: number,
            depth,
            expanded: false,
            place: seen.1,
            changed,
            expression: child["evaluateName"].as_str().map(str::to_owned),
            failed: false,
        });
    }
    let opened: Vec<String> = rows
        .iter()
        .filter(|row| row.reference != 0 && session.memory.opened.contains(&row.place))
        .map(|row| row.place.clone())
        .collect();
    session.variables.splice(index + 1..=index, rows);
    for place in opened {
        let row = session.variables.iter().position(|row| row.place == place);
        if let Some(row) = row {
            session.toggle(row);
        }
    }
}

/// What an adapter says about a stop: the class of an exception and its message.
fn about(body: &Value) -> String {
    let part = |name: &str| body[name].as_str().unwrap_or_default();
    match (part("text"), part("description")) {
        ("", other) | (other, "") => other.to_owned(),
        (text, description) if text == description => text.to_owned(),
        (text, description) => format!("{text}: {description}"),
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
                about: about(body),
            };
            session.send(
                "stackTrace",
                &json!({"threadId": thread, "startFrame": 0, "levels": 50}),
                Pending::StackTrace,
            );
        }
        Some("continued") => session.go_on(),
        Some("output") if body["category"] != "telemetry" => {
            let note = body["category"] == "console";
            session.write(body["output"].as_str().unwrap_or_default(), note);
        }
        Some("process") if session.listens.is_some() => {
            body["name"]
                .as_str()
                .unwrap_or_default()
                .clone_into(&mut session.program);
        }
        Some("terminated") => session.state = State::Ended(t!("debugger.ended").into_owned()),
        Some("exited") => {
            session.state = State::Ended(
                t!(
                    "debugger.ended_code",
                    code = body["exitCode"].as_i64().unwrap_or(0)
                )
                .into_owned(),
            );
        }
        _ => {}
    }
}

impl App {
    /// Set or clear a breakpoint; a running session learns of it at once.
    pub(super) fn toggle_breakpoint(&mut self, path: &Path, line: usize) {
        let there = self.debugger.breakpoint(path, line).is_some();
        let breakpoint = (!there).then(Breakpoint::default);
        self.change_breakpoint(path, line, breakpoint);
    }

    /// Puts a breakpoint in a line in place of the one there, or takes it away.
    pub(super) fn change_breakpoint(
        &mut self,
        path: &Path,
        line: usize,
        breakpoint: Option<Breakpoint>,
    ) {
        let breakpoints = &mut self.debugger.breakpoints;
        let lines = breakpoints.entry(path.to_path_buf()).or_default();
        match breakpoint {
            Some(breakpoint) => lines.insert(line, breakpoint),
            None => lines.remove(&line),
        };
        let lines = lines.clone();
        self.debugger.texts.remove(path);
        if let (Some(session), Some(root)) = (
            self.debugger.session.as_mut(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) && matches!(session.state, State::Running | State::Stopped { .. })
        {
            session.set_breakpoints(&root.join(path), &lines);
        }
    }

    /// A running session learns of other exceptions at once.
    pub(super) fn exceptions_changed(&mut self) {
        let debugger = &mut self.debugger;
        if let Some(session) = &mut debugger.session
            && matches!(session.state, State::Running | State::Stopped { .. })
        {
            session.set_exceptions(&debugger.exceptions);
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
        self.panels.show(crate::Dock::Debug);
        self.debugger.error = None;
        self.ask_debug_plugins(ctx);
        if self.debugger.known.poll() {
            self.debugger.preparing = Some(Preparing::List);
            return;
        }
        let target = match self.debug_target() {
            Ok(target) => target,
            Err(error) => {
                self.debugger.error = Some(error);
                return;
            }
        };
        match target {
            Target::Plugin(path, found) => self.prepare_plugin(path, found, root, ctx),
            Target::Python(ref path) | Target::Php(ref path) | Target::Other(ref path, _) => {
                self.launch_debugger(&target, &root.join(path), ctx);
            }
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
                        Ok(output) if output.status.success() => {
                            cargo_binary(&String::from_utf8_lossy(&output.stdout))
                                .ok_or_else(|| t!("debugger.error.no_binary").into_owned())
                        }
                        Ok(output) => Err(t!(
                            "debugger.error.build_failed",
                            output = String::from_utf8_lossy(&output.stderr)
                        )
                        .into_owned()),
                        Err(error) => Err(t!("debugger.error.cargo", error = error).into_owned()),
                    };
                    let _ = sender.send(result);
                    repaint.request_repaint();
                });
                self.debugger.build = Some(receiver);
                self.debugger.building = true;
            }
        }
    }

    /// Waits for Xdebug in programs that somebody else starts, such as a web server.
    pub(super) fn listen_for_xdebug(&mut self, ctx: &Context) {
        let Some(workspace) = self.workspace.as_ref().filter(|_| !self.debugger.active()) else {
            return;
        };
        let root = workspace.root().to_path_buf();
        let port = workspace.settings.debug_port.unwrap_or(XDEBUG_PORT);
        let launcher = self.launcher(workspace);
        self.panels.show(crate::Dock::Debug);
        self.debugger.error = None;
        let (sender, maps) = mpsc::channel();
        let tools = workspace::tools_dir();
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let ask = |target: &crate::run_targets::Target| {
                let known =
                    launcher.paths(&target.saved.id, &crate::run_targets::Cancel::default());
                crate::run_targets::paths::PathMap::new(&launcher.root, &known.pairs)
            };
            let _ = sender.send(launcher.targets.iter().map(ask).collect());
        });
        let launch = json!({"name": "Neruvik", "port": port});
        match Session::start(
            &root,
            &Tool::default(),
            launch,
            xdebug::Remote::new(maps),
            ctx,
        ) {
            Ok(mut session) => {
                session.watches.clone_from(&self.debugger.watches);
                self.debugger.session = Some(session);
            }
            Err(error) => self.debugger.error = Some(error.to_string()),
        }
    }

    /// Whether the project can have PHP that somebody else starts.
    pub(super) fn has_php(&self) -> bool {
        let root = self.workspace.as_ref().map(crate::Workspace::root);
        matches!(self.debug_target(), Ok(Target::Php(_)))
            || root.is_some_and(|root| root.join("composer.json").is_file())
    }

    /// The running session shows the values of the expressions as they are now.
    pub(super) fn watches_changed(&mut self) {
        let debugger = &mut self.debugger;
        if let Some(session) = &mut debugger.session {
            session.watch(&debugger.watches);
        }
    }

    /// What F5 would start, or why nothing.
    pub(super) fn debug_target(&self) -> Result<Target, String> {
        let active = self.active.map(|index| self.tabs[index].relative.clone());
        let root = self.workspace.as_ref().map(crate::Workspace::root);
        let is = |ending: &str| {
            let ext = active.as_ref().and_then(|path| path.extension());
            ext.is_some_and(|ext| ext == ending)
        };
        let settings = self.workspace.as_ref().map(|workspace| &workspace.settings);
        let adapters = settings.map_or(&[][..], |settings| &settings.debuggers);
        let adapter = active
            .as_ref()
            .and_then(|path| adapters::find(path, adapters));
        match &active {
            Some(path) if let Some(adapter) = adapter => {
                Ok(Target::Other(path.clone(), Box::new(adapter)))
            }
            Some(path) if let Some(found) = self.debugger.known.find(path) => {
                Ok(Target::Plugin(path.clone(), found.clone()))
            }
            Some(path) if is("py") => Ok(Target::Python(path.clone())),
            Some(path) if is("php") => Ok(Target::Php(path.clone())),
            _ if root.is_some_and(|root| root.join("Cargo.toml").is_file()) => Ok(Target::Native),
            _ if self.debugger.known.is_asking() => Err(t!("debugger.asks_plugins").into_owned()),
            _ => Err(match self.debugger.known.problem() {
                Some(problem) => problem.to_owned(),
                None => t!("debugger.error.unsupported_file").into_owned(),
            }),
        }
    }

    fn launch_debugger(&mut self, target: &Target, program: &Path, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let root = workspace.root().to_path_buf();
        let command = match adapter(target, &workspace.settings.debug_adapter) {
            Ok(command) => Tool::from(adapters::filled(&command, program, &root)),
            Err(error) => {
                self.debugger.error = Some(error);
                return;
            }
        };
        let launch = launch_arguments(target, program, &root);
        match Session::start(&root, &command, launch, xdebug::Remote::default(), ctx) {
            Ok(mut session) => {
                session.watches.clone_from(&self.debugger.watches);
                session.dialect = match target {
                    Target::Python(_) => breakpoints::Dialect::Python,
                    Target::Native => breakpoints::Dialect::Native,
                    Target::Php(_) | Target::Other(..) | Target::Plugin(..) => {
                        breakpoints::Dialect::Both
                    }
                };
                // Some arguments name a directory in place of it.
                if let Target::Other(path, _) = target {
                    session.program = name(path);
                }
                self.debugger.session = Some(session);
            }
            Err(error) => {
                let command = command.command.join(" ");
                let message = if matches!(target, Target::Python(_)) {
                    t!(
                        "debugger.error.adapter_python",
                        command = command,
                        error = error
                    )
                } else {
                    t!("debugger.error.adapter", command = command, error = error)
                };
                self.debugger.error = Some(message.into_owned());
            }
        }
    }

    /// The plugins are only asked once somebody wants to debug.
    pub(super) fn ask_debug_plugins(&mut self, ctx: &Context) {
        if self.workspace.is_some() {
            let plugins = self.debug_plugins.plugins();
            self.debugger.known.ask(&plugins, ctx);
        }
    }

    /// Asks a plugin how to start a file, on a thread.
    fn prepare_plugin(
        &mut self,
        file: PathBuf,
        found: plugins::Found,
        root: PathBuf,
        ctx: &Context,
    ) {
        let plugins = self.debugger.known.plugins();
        let cancel = crate::run_targets::Cancel::default();
        let (sender, answer) = mpsc::channel();
        let (path, cancelled) = (root.join(&file), cancel.clone());
        let (tools, ctx) = (workspace::tools_dir(), ctx.clone());
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let prepared = plugins::prepare(&plugins, &found, (&path, &root), &cancelled);
            let _ = sender.send(prepared);
            ctx.request_repaint();
        });
        self.debugger.session = None;
        self.debugger.preparing = Some(Preparing::File(Asked {
            file,
            answer,
            cancel,
        }));
    }

    /// Starts what waited for plugins.
    fn poll_debug_plugins(&mut self, ctx: &Context) {
        let asking = self.debugger.known.poll();
        let asked = match &self.debugger.preparing {
            Some(Preparing::File(asked)) => asked,
            Some(Preparing::List) if !asking => {
                self.debugger.preparing = None;
                self.start_debugging(ctx);
                return;
            }
            _ => return,
        };
        let answer = match asked.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.debugger.preparing = None;
                return;
            }
        };
        let program = name(&asked.file);
        self.debugger.preparing = None;
        let Some(root) = self.workspace.as_ref().map(crate::Workspace::root) else {
            return;
        };
        let started = answer.and_then(|prepared| {
            let plugins::Prepared {
                tool,
                arguments,
                scratch,
            } = prepared;
            let remote = xdebug::Remote::default();
            let session = Session::start(root, &tool, arguments, remote, ctx);
            let session = session.map_err(|error| {
                let command = tool.command.join(" ");
                t!("debugger.error.adapter", command = command, error = error).into_owned()
            });
            session.map(|session| Session {
                program,
                dialect: breakpoints::Dialect::Both,
                watches: self.debugger.watches.clone(),
                _scratch: Some(scratch),
                ..session
            })
        });
        match started {
            Ok(session) => self.debugger.session = Some(session),
            Err(error) => self.debugger.error = Some(error),
        }
    }

    /// Follow the build and the adapter: configure, show where the program stopped.
    pub(super) fn poll_debugger(&mut self, ctx: &Context) {
        self.poll_debug_plugins(ctx);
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
                            session.set_breakpoints(&root.join(path), lines);
                        }
                        session.set_exceptions(&self.debugger.exceptions);
                        session.send("configurationDone", &json!({}), Pending::Other);
                        session.state = State::Running;
                    }
                    stopped |= handled.stopped;
                    if handled.refused.is_some() {
                        self.debugger.error = handled.refused;
                        self.debugger.session = None;
                        return;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !matches!(session.state, State::Ended(_)) {
                        session.state = State::Ended(t!("debugger.adapter_ended").into_owned());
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
pub(crate) mod tests {
    use super::*;

    /// A session without an adapter: [`stop`] says what it would answer.
    pub(crate) fn session(root: &Path) -> Session {
        // Nobody reads what is sent, and nothing comes.
        let (input, _) = mpsc::sync_channel(64);
        let (_, messages) = mpsc::channel();
        let client = Client {
            child: None,
            input,
            messages,
            seq: 0,
        };
        let launch = json!({"program": root.join("app.py")});
        Session::new(root, client, HashMap::new(), launch)
    }

    fn answer(session: &mut Session, which: impl Fn(&Pending) -> bool, body: &Value) {
        let mut waiting = session.pending.iter();
        let id = waiting
            .find(|(_, pending)| which(pending))
            .map(|(id, _)| *id);
        let id = id.expect("a request that waits");
        let message = json!({"type": "response", "request_seq": id, "body": body});
        handle(session, &message);
    }

    /// The program stops in `total`, with these locals.
    pub(crate) fn stop(session: &mut Session, locals: &Value) {
        let event = json!({"type": "event", "event": "stopped",
            "body": {"reason": "breakpoint", "threadId": 1}});
        handle(session, &event);
        let file = session.root.join("app.py");
        let library = Path::new("/usr/lib/python3/runpy.py");
        let frames = json!({"stackFrames": [
            {"id": 1, "name": "sum", "line": 3, "source": {"path": library}},
            {"id": 2, "name": "total", "line": 9, "source": {"path": file}},
            {"id": 3, "name": "<module>", "line": 15, "source": {"path": file}},
            {"id": 4, "name": "_run_code", "line": 88},
        ]});
        answer(session, |it| matches!(it, Pending::StackTrace), &frames);
        let scopes = json!({"scopes": [
            {"name": "Locals", "variablesReference": 1, "expensive": false},
            {"name": "Globals", "variablesReference": 2, "expensive": true},
        ]});
        answer(session, |it| matches!(it, Pending::Scopes), &scopes);
        let locals = json!({"variables": locals});
        answer(session, |it| matches!(it, Pending::Variables(_)), &locals);
    }

    #[test]
    fn values_that_changed_and_open_branches_are_remembered() {
        let root = std::env::temp_dir();
        let mut session = session(&root);
        let locals = |total: &str| {
            json!([
                {"name": "cart", "value": "Cart", "type": "Cart", "variablesReference": 5},
                {"name": "total", "value": total, "type": "float"},
                {"name": "total", "value": "0", "type": "int"},
            ])
        };
        stop(&mut session, &locals("1.5"));
        assert_eq!(session.frame, 1, "the library is not of the project");
        let names = |session: &Session| -> Vec<String> {
            let rows = session.variables.iter();
            rows.map(|row| row.name.clone()).collect()
        };
        assert_eq!(
            names(&session),
            ["Watched", "Locals", "cart", "total", "total", "Globals"]
        );
        assert!(session.variables.iter().all(|row| !row.changed));
        session.press(2);
        let items = json!({"variables": [{"name": "items", "value": "[1]"}]});
        answer(
            &mut session,
            |it| matches!(it, Pending::Variables(_)),
            &items,
        );
        assert_eq!(session.variables[3].depth, 2);

        session.command("next");
        assert!(session.variables.is_empty() && session.state == State::Running);
        stop(&mut session, &locals("2.5"));
        let changed: Vec<bool> = session.variables.iter().map(|row| row.changed).collect();
        assert_eq!(changed, [false, false, false, true, false, false]);
        assert!(session.variables[2].expanded, "it was open before");
        answer(
            &mut session,
            |it| matches!(it, Pending::Variables(_)),
            &items,
        );
        assert!(!session.variables[3].changed);

        // The locals stay folded too.
        session.press(1);
        assert_eq!(names(&session), ["Watched", "Locals", "Globals"]);
        session.command("next");
        let event = json!({"type": "event", "event": "stopped", "body": {"threadId": 1}});
        handle(&mut session, &event);
        let frames = json!({"stackFrames": [{"id": 2, "name": "total", "line": 9}]});
        answer(
            &mut session,
            |it| matches!(it, Pending::StackTrace),
            &frames,
        );
        let scopes = json!({"scopes": [{"name": "Locals", "variablesReference": 1}]});
        answer(&mut session, |it| matches!(it, Pending::Scopes), &scopes);
        assert!(!session.variables[1].expanded);
    }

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
            .insert(3, Breakpoint::default());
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

    /// F5, until the plugins have said what they know.
    pub(super) fn start(app: &mut App, ctx: &Context) {
        app.start_debugging(ctx);
        assert!(wait(app, ctx, |app| !app.debugger.is_preparing()));
    }

    pub(super) fn wait(app: &mut App, ctx: &Context, done: impl Fn(&App) -> bool) -> bool {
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
        start(&mut app, &ctx);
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
            .press(point);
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
        start(&mut app, &ctx);
        let ended = wait(&mut app, &ctx, |app| !app.debugger.active());
        let session = app.debugger.session.as_ref().ok_or("no session")?;
        assert!(ended, "{:?}", session.state);
        assert!(
            matches!(&session.state, State::Ended(why) if why.contains("ended")),
            "{:?}",
            session.state
        );
        Ok(())
    }

    const PHP: &str = r#"<?php
class Cart {
    protected ?string $note = null;

    public function __construct(private array $items) {}
    public function total(float $discount): float {
        $total = 0;
        foreach ($this->items as $name => $item) {
            $total += $item;
        }
        return $total * (1 - $discount);
    }
}
echo "Zażółć\n";
$cart = new Cart(['a "b" \\ ż' => 100, 'many' => 64.5]);
$many = range(1, 250);
echo $cart->total(0.5), "\n";
fwrite(STDERR, "done\n");
exit(3);
"#;

    pub(super) fn session(app: &App) -> &Session {
        app.debugger.session.as_ref().expect("a session")
    }

    pub(super) fn value<'a>(app: &'a App, name: &str) -> Option<&'a str> {
        let mut rows = session(app).variables.iter();
        rows.find(|row| row.name == name).map(|row| &*row.value)
    }

    pub(super) fn press(app: &mut App, name: &str) {
        let mut rows = session(app).variables.iter();
        let index = rows.position(|row| row.name == name).expect(name);
        let session = app.debugger.session.as_mut().expect("a session");
        session.press(index);
    }

    #[test]
    #[ignore = "needs PHP with Xdebug 3"]
    fn php_stops_steps_and_ends_under_xdebug() {
        let temp = tempfile::tempdir().expect("a directory");
        let root = temp.path().join("mój sklep");
        fs::create_dir(&root).expect("a directory");
        fs::write(root.join("cart.php"), PHP).expect("a file");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        let file = Path::new("cart.php");
        app.open_tab(file);
        app.toggle_breakpoint(file, 8);
        start(&mut app, &ctx);
        let at = |app: &App, line: usize, name: &str| {
            let frame = session(app).frames.first();
            frame.is_some_and(|frame| frame.line == line) && value(app, name).is_some()
        };
        assert!(
            wait(&mut app, &ctx, |app| at(app, 9, "$total")),
            "{:?} {:?}",
            session(&app).state,
            session(&app).output
        );
        assert_eq!(app.debugger.stopped_at(&root, file), Some(8));
        assert!(!session(&app).pauses());
        let names: Vec<&str> = session(&app).frames.iter().map(|it| &*it.name).collect();
        assert_eq!(names, ["Cart->total", "{main}"]);
        assert_eq!(value(&app, "$item"), Some("100"));
        assert_eq!(value(&app, "$name"), Some(r#""a "b" \ ż""#));
        assert_eq!(value(&app, "$this"), Some("2 properties"));
        press(&mut app, "$this");
        assert!(wait(&mut app, &ctx, |app| value(app, "items").is_some()));
        press(&mut app, "items");
        assert!(wait(&mut app, &ctx, |app| value(app, "many").is_some()));
        assert_eq!(value(&app, r#"a "b" \ ż"#), Some("100"));

        // A breakpoint that comes while the program is stopped counts at once.
        // Nothing runs in the line with the brace, so the next one has to do.
        app.toggle_breakpoint(file, 9);
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| at(app, 9, "$total")));
        assert_eq!(value(&app, "$item"), Some("64.5"));
        let total = session(&app)
            .variables
            .iter()
            .find(|row| row.name == "$total");
        assert!(total.is_some_and(|row| row.changed));
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| at(app, 11, "$total")));
        app.debug_step("stepOut");
        assert!(wait(&mut app, &ctx, |app| at(app, 17, "$many")));
        press(&mut app, "$many");
        assert!(wait(&mut app, &ctx, |app| value(app, "\u{2026}").is_some()));
        assert_eq!(value(&app, "\u{2026}"), Some("150 more"));
        press(&mut app, "\u{2026}");
        assert!(wait(&mut app, &ctx, |app| value(app, "150").is_some()));
        app.debug_step("next");
        assert!(wait(&mut app, &ctx, |app| at(app, 18, "$cart")));
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
        let session = session(&app);
        assert!(matches!(&session.state, State::Ended(why) if why.contains("code 3")));
        assert_eq!(session.output, "Zażółć\n82.25\ndone\n");
    }

    const SHOP: &str = r#"<?php
class Cart {
    private $items = ['a' => 1];
    public function add(int $n): int {
        $sum = $n + $this->items['a'];
        return $sum;
    }
}
class Lost extends RuntimeException {}
$rate = 2;
$cart = new Cart;
for ($i = 1; $i <= 6; $i++) {
    $cart->add($i);
}
try { throw new Lost('found'); } catch (Lost $e) {}
echo $undefined ?? 'rate ', $rate, "\n";
echo $missing;
throw new LogicException('end');
"#;

    fn change(app: &mut App, ctx: &Context, (name, text): (&str, &str)) -> Option<String> {
        let mut rows = session(app).variables.iter();
        let index = rows.position(|row| row.name == name).expect(name);
        let session = app.debugger.session.as_mut().expect("a session");
        session.edit(index);
        session.edit.as_mut().expect("a field").text = text.into();
        session.change();
        let done = |app: &App| {
            let edit = app
                .debugger
                .session
                .as_ref()
                .and_then(|it| it.edit.as_ref());
            edit.is_none_or(|edit| edit.error.is_some())
        };
        assert!(wait(app, ctx, done), "{name}");
        let rows = |app: &App| {
            app.debugger
                .session
                .as_ref()
                .is_some_and(|it| it.variables.len() > 5)
        };
        assert!(wait(app, ctx, rows), "{name}");
        let edit = app.debugger.session.as_mut().and_then(|it| it.edit.take());
        edit.and_then(|edit| edit.error)
    }

    #[test]
    #[ignore = "needs PHP with Xdebug 3"]
    fn php_has_conditions_exceptions_and_new_values() {
        let temp = tempfile::tempdir().expect("a directory");
        fs::write(temp.path().join("shop.php"), SHOP).expect("a file");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(temp.path(), &ctx);
        let file = Path::new("shop.php");
        app.open_tab(file);
        let mut set = |line: usize, condition: &str, hits: Option<Hits>, log: &str, off: bool| {
            let (condition, log) = (condition.to_owned(), log.to_owned());
            let breakpoint = Breakpoint {
                off,
                condition,
                hits,
                log,
            };
            app.change_breakpoint(file, line, Some(breakpoint));
        };
        set(4, "$n > 2", Some(Hits::From(2)), "", false);
        set(
            5,
            "$n % 2 == 0",
            None,
            "{$n}: {$sum} {$this->items} {nope(}",
            false,
        );
        set(11, "", None, "", true);
        set(12, "$i >", None, "", false);
        app.debugger.exceptions.errors = true;
        app.debugger
            .exceptions
            .classes
            .insert("\\Lost".into(), true);
        start(&mut app, &ctx);
        let at = |app: &App, line: usize, name: &str| {
            let frame = session(app).frames.first();
            frame.is_some_and(|frame| frame.line == line) && value(app, name).is_some()
        };
        assert!(wait(&mut app, &ctx, |app| at(app, 5, "$n")));
        assert_eq!(
            value(&app, "$n"),
            Some("4"),
            "the second hit of the condition"
        );
        let output = &session(&app).output;
        assert!(output.contains("2: 3 1 element {"), "{output}");
        assert!(output.contains("shop.php:13: Xdebug cannot read the condition $i >"));

        // The global variables are there in every function, and all can be changed.
        press(&mut app, "Globals");
        assert!(wait(&mut app, &ctx, |app| value(app, "$rate").is_some()));
        assert_eq!(change(&mut app, &ctx, ("$n", "10 * 2")), None);
        assert!(wait(&mut app, &ctx, |app| value(app, "$n") == Some("20")));
        assert!(wait(&mut app, &ctx, |app| value(app, "$rate").is_some()));
        assert_eq!(change(&mut app, &ctx, ("$rate", "$n + 1")), None);
        assert!(wait(&mut app, &ctx, |app| value(app, "$rate") == Some("21")));
        press(&mut app, "$this");
        assert!(wait(&mut app, &ctx, |app| value(app, "items").is_some()));
        assert_eq!(
            change(&mut app, &ctx, ("items", "['a' => 5, 'b' => 6]")),
            None
        );
        assert!(wait(&mut app, &ctx, |app| value(app, "items")
            == Some("2 elements")));
        assert!(change(&mut app, &ctx, ("$n", "1 +")).is_some());
        assert!(change(&mut app, &ctx, ("$this", "1")).is_some());
        // The private property of an object in another function.
        app.debugger
            .session
            .as_mut()
            .expect("a session")
            .select_frame(1);
        assert!(wait(&mut app, &ctx, |app| value(app, "$cart").is_some()));
        assert_eq!(change(&mut app, &ctx, ("$i", "5")), None);
        assert!(wait(&mut app, &ctx, |app| value(app, "$i") == Some("5")));

        // Exceptions and warnings say what is wrong.
        app.change_breakpoint(file, 4, None);
        let about = |app: &App, wanted: &str| {
            matches!(&session(app).state,
            State::Stopped { about, .. } if about.contains(wanted))
        };
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| about(app, "Lost: found")
            && at(app, 15, "$cart")));
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| about(
            app,
            "Warning: Undefined variable $missing"
        )));
        assert!(session(&app).output.contains("rate 21"));
        app.debug_step("continue");
        let uncaught = "Uncaught LogicException: end";
        assert!(wait(&mut app, &ctx, |app| about(app, uncaught)
            && !session(app).frames.is_empty()));
        assert_eq!(session(&app).frames[0].line, 18);
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
    }
}
