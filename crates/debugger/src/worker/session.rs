//! A session: what the adapter of a language says, and what the person wants from it.

use crate::breakpoints::{self, Dialect};
use crate::client::Client;
use neruvik_debugger::{
    Abilities, Action, Exceptions, Lines, StackFrame, Start, State, Update, Variable, View, WATCHED,
};
use neruvik_plugin_api::targets::PathPair;
use rust_i18n::t;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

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

/// Happened once, and is told once.
#[derive(Default)]
struct News {
    stopped: bool,
    reread: bool,
    unchanged: Option<String>,
    refused: Option<String>,
}

/// Where the files of the project are in each run target.
type Paths = Vec<Vec<PathPair>>;

pub(crate) struct Session {
    client: Client,
    pending: HashMap<i64, Pending>,
    launch: Value,
    root: PathBuf,
    memory: Memory,
    view: View,
    /// What the editor has.
    told: View,
    news: News,
    /// The number of the last action.
    act: u64,
    /// The editor cleared what it showed when it sent the last action, so it gets all of it.
    resend: bool,
    listens: bool,
    breakpoints: BTreeMap<PathBuf, Lines>,
    exceptions: Exceptions,
    watches: Vec<String>,
    /// What the adapter said that it can do.
    capabilities: Value,
    dialect: Dialect,
    /// Until the adapter knows them.
    paths: Option<Paths>,
}

impl Session {
    /// Starts the adapter. Its messages come from the receiver, for [`handle`].
    pub(crate) fn start(start: Start) -> io::Result<(Self, Receiver<Value>)> {
        let (client, messages) = Client::start(&start.adapter)?;
        Ok((Self::new(start, client), messages))
    }

    fn new(start: Start, client: Client) -> Self {
        let view = View::new(start.program);
        let mut session = Self {
            client,
            pending: HashMap::new(),
            launch: start.launch,
            root: start.root,
            memory: Memory::default(),
            told: view.clone(),
            view,
            news: News::default(),
            act: 0,
            resend: false,
            listens: start.listens,
            breakpoints: start.breakpoints,
            exceptions: start.exceptions,
            watches: start.watches,
            capabilities: Value::Null,
            dialect: Dialect {
                of_adapter: start.dialect,
                counted: start.counted,
            },
            paths: None,
        };
        session.send(
            "initialize",
            &json!({"clientID": "neruvik", "clientName": "Neruvik", "adapterID": "neruvik",
                   "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
                   "supportsVariableType": true, "supportsRunInTerminalRequest": false,
                   "locale": start.locale}),
            Pending::Initialize,
        );
        session
    }

    /// The process of the adapter.
    pub(crate) fn adapter(&self) -> Option<u32> {
        self.client.process()
    }

    /// What the editor does not know yet.
    pub(crate) fn update(&mut self) -> Option<Update> {
        let News {
            stopped,
            reread,
            unchanged,
            refused,
        } = std::mem::take(&mut self.news);
        let news = stopped || reread || unchanged.is_some() || refused.is_some();
        let resend = std::mem::take(&mut self.resend);
        let mut update = match self.view.since(&self.told) {
            Some(update) => update,
            None if news || resend => Update::default(),
            None => return None,
        };
        if resend {
            update.state = Some(self.view.state.clone());
            update.frames = Some(self.view.frames.clone());
            update.frame = Some(self.view.frame);
            update.variables = Some(self.view.variables.clone());
        }
        self.told.clone_from(&self.view);
        Some(Update {
            act: self.act,
            stopped,
            reread,
            unchanged,
            refused,
            ..update
        })
    }

    /// Does what the person wants.
    pub(crate) fn act(&mut self, number: u64, action: Action) {
        self.act = number;
        match action {
            Action::Command(command) => {
                self.command(&command);
                if command != "pause" {
                    self.resend = true;
                }
            }
            Action::Stop => self.stop(),
            Action::Breakpoints { file, lines } => {
                if self.is_configured() {
                    self.set_breakpoints(&file, &lines);
                }
                self.breakpoints.insert(file, lines);
            }
            Action::Exceptions(exceptions) => {
                self.exceptions = exceptions;
                if self.is_configured() {
                    self.set_exceptions();
                }
            }
            Action::Watches(watches) => {
                self.watches = watches;
                if self.thread().is_some() {
                    self.select_frame(self.view.frame);
                }
            }
            Action::Ask(expression) => self.ask(&expression),
            Action::Frame(index) => {
                self.select_frame(index);
                self.resend = true;
            }
            Action::Press(place) => self.press(&place),
            Action::Change { place, value } => self.change(&place, &value),
            Action::Paths(paths) => {
                self.paths = Some(paths);
                self.tell_paths();
            }
        }
    }

    /// The adapter has got the breakpoints, and the program is not over.
    fn is_configured(&self) -> bool {
        matches!(self.view.state, State::Running | State::Stopped { .. })
    }

    /// The adapter is gone.
    pub(crate) fn adapter_ended(&mut self) {
        if !matches!(self.view.state, State::Ended(_)) {
            self.view.state = State::Ended(t!("debugger.adapter_ended").into_owned());
        }
    }

    fn configure(&mut self) {
        for (path, lines) in std::mem::take(&mut self.breakpoints) {
            self.set_breakpoints(&path, &lines);
            self.breakpoints.insert(path, lines);
        }
        self.set_exceptions();
        self.send("configurationDone", &json!({}), Pending::Other);
        if self.dialect.of_adapter.starts_at_once {
            self.start_program();
        }
        self.view.state = State::Running;
    }

    fn start_program(&mut self) {
        let launch = self.launch.clone();
        let how = if launch["request"] == "attach" {
            "attach"
        } else {
            "launch"
        };
        self.send(how, &launch, Pending::Launch);
    }

    fn send(&mut self, command: &str, arguments: &Value, pending: Pending) {
        let id = self.client.request(command, arguments);
        self.pending.insert(id, pending);
    }

    fn set_breakpoints(&mut self, file: &Path, lines: &Lines) {
        let breakpoints = breakpoints::request(lines, &file.to_string_lossy(), &self.dialect);
        self.send(
            "setBreakpoints",
            &json!({"source": {"path": file, "name": name(file)}, "breakpoints": breakpoints}),
            Pending::Other,
        );
    }

    fn set_exceptions(&mut self) {
        if let Some(wanted) = breakpoints::exceptions(&self.exceptions, &self.capabilities) {
            self.send("setExceptionBreakpoints", &wanted, Pending::Other);
        }
    }

    /// Tells the adapter about the run targets, once both are ready.
    fn tell_paths(&mut self) {
        if self.capabilities["supportsPathsRequest"] == true
            && let Some(targets) = self.paths.take()
        {
            self.send("paths", &json!({"targets": targets}), Pending::Other);
        }
    }

    /// Asks the adapter to take the new value.
    fn change(&mut self, place: &str, value: &str) {
        let mut rows = self.view.variables.iter();
        if let Some(row) = rows.find(|row| row.place == place) {
            let arguments = json!({"variablesReference": row.parent, "name": row.name,
                "value": value});
            self.send("setVariable", &arguments, Pending::Change);
        }
    }

    /// Asks for the value of an expression in the chosen frame.
    fn evaluate(&mut self, expression: &str, pending: Pending) {
        let Some(frame) = self.view.frames.get(self.view.frame).map(|frame| frame.id) else {
            return;
        };
        // Some adapters have commands of their own there.
        let once = matches!(pending, Pending::Ask) && !self.dialect.of_adapter.commands;
        let context = if once { "repl" } else { "watch" };
        let arguments = json!({"expression": expression, "frameId": frame, "context": context});
        self.send("evaluate", &arguments, pending);
    }

    /// Calculates an expression, and writes it and its value to the output.
    fn ask(&mut self, expression: &str) {
        if matches!(self.view.state, State::Stopped { .. }) {
            self.write(&format!("> {expression}\n"), false);
            self.evaluate(expression, Pending::Ask);
        }
    }

    /// Adds to the output. A note is not from the program.
    fn write(&mut self, text: &str, note: bool) {
        let start = self.view.output.len();
        self.view.output.push_str(text);
        if note {
            self.view.notes.push(start..self.view.output.len());
        }
        if self.view.output.len() > 100_000 {
            let cut = self.view.output.len() - 80_000;
            let cut =
                (cut..self.view.output.len()).find(|at| self.view.output.is_char_boundary(*at));
            let cut = cut.unwrap_or(0);
            self.view.output.drain(..cut);
            self.view.notes.retain(|note| note.end > cut);
            for note in &mut self.view.notes {
                *note = note.start.saturating_sub(cut)..note.end - cut;
            }
        }
    }

    /// The watched expressions below their group, whose values come later.
    fn show_watches(&mut self) {
        let Some(at) = self.view.variables.iter().position(Variable::is_watched) else {
            return;
        };
        self.view.variables[at].expanded = true;
        let watches = self.watches.clone();
        for (index, watch) in watches.into_iter().enumerate() {
            let place = format!("{WATCHED}\n{watch}");
            let row = Variable {
                depth: 1,
                kind: String::new(),
                expression: Some(watch.clone()),
                ..Variable::scope(watch.clone(), place.clone(), 0)
            };
            self.view.variables.insert(at + 1 + index, row);
            self.evaluate(&watch, Pending::Watch(place));
        }
    }

    /// The value of a watched expression, or why there is none.
    fn watched(&mut self, place: &str, value: Result<&Value, String>) {
        let function = self.function();
        let Some(index) = self
            .view
            .variables
            .iter()
            .position(|row| row.place == place)
        else {
            return;
        };
        let row = &mut self.view.variables[index];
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
        match self.view.state {
            State::Stopped { thread, .. } => Some(thread),
            _ => None,
        }
    }

    /// Continue, step or pause the stopped thread.
    fn command(&mut self, command: &str) {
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
        if matches!(self.view.state, State::Stopped { .. }) {
            self.memory.before = std::mem::take(&mut self.memory.now);
        }
        self.view.go_on();
        // The call stack of the last stop can still be on its way.
        self.pending
            .retain(|_, pending| !matches!(pending, Pending::StackTrace));
        self.forget_variables();
    }

    /// Whether a file is of the project, and not of a library.
    fn is_own(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
            || dunce::canonicalize(&self.root).is_ok_and(|root| path.starts_with(root))
    }

    /// The function of the chosen frame.
    fn function(&self) -> String {
        let frame = self.view.frames.get(self.view.frame);
        frame.map_or_else(String::new, |frame| frame.name.clone())
    }

    /// Clear the variables, and drop the answers still on the way for rows that are gone.
    fn forget_variables(&mut self) {
        self.news.reread = true;
        self.view.variables.clear();
        self.pending.retain(|_, pending| !{
            matches!(
                pending,
                Pending::Scopes | Pending::Variables(_) | Pending::Watch(_)
            )
        });
    }

    fn stop(&mut self) {
        self.send(
            "disconnect",
            &json!({"terminateDebuggee": true}),
            Pending::Other,
        );
        self.view.state = State::Ended(t!("debugger.stopped").into_owned());
    }

    /// The scopes of the chosen frame.
    fn select_frame(&mut self, index: usize) {
        let Some(id) = self.view.frames.get(index).map(|frame| frame.id) else {
            return;
        };
        self.view.frame = index;
        self.forget_variables();
        self.send("scopes", &json!({"frameId": id}), Pending::Scopes);
    }

    /// Show or hide a variable's children, also at the next stop.
    fn press(&mut self, place: &str) {
        let mut rows = self.view.variables.iter();
        let Some(index) = rows.position(|row| row.place == place && row.reference != 0) else {
            return;
        };
        let row = &self.view.variables[index];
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
        let Some(row) = self.view.variables.get_mut(index) else {
            return;
        };
        if row.reference == 0 {
            return;
        }
        if row.expanded {
            row.expanded = false;
            let depth = row.depth;
            let end = self.view.variables[index + 1..]
                .iter()
                .position(|child| child.depth <= depth)
                .map_or(self.view.variables.len(), |at| index + 1 + at);
            self.view.variables.drain(index + 1..end);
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

/// Takes a message of the adapter.
pub(crate) fn handle(session: &mut Session, message: &Value) {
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
                } else if matches!(pending, Pending::Change) {
                    session.news.unchanged = Some(reason.into_owned());
                } else if matches!(pending, Pending::Launch | Pending::Initialize) {
                    session.news.refused = Some(if message["body"]["whole"] == true {
                        reason.into_owned()
                    } else {
                        t!("debugger.error.refused", reason = reason).into_owned()
                    });
                }
                return;
            }
            response(session, &pending, &message["body"]);
        }
        Some("event") => event(session, message),
        Some("request") => session.client.refuse(message),
        _ => {}
    }
}

fn response(session: &mut Session, pending: &Pending, body: &Value) {
    match pending {
        Pending::Initialize => {
            session.capabilities = body.clone();
            session.view.abilities = Abilities {
                pauses: body["supportsPauseRequest"] != false,
                changes: body["supportsSetVariable"] == true,
            };
            session.tell_paths();
            if !session.dialect.of_adapter.starts_at_once {
                session.start_program();
            }
        }
        Pending::StackTrace => {
            session.view.frames = body["stackFrames"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|frame| {
                    let path = frame["source"]["path"].as_str().map(PathBuf::from);
                    StackFrame {
                        own: path.as_ref().is_some_and(|path| session.is_own(path)),
                        id: frame["id"].as_i64().unwrap_or(0),
                        name: frame["name"].as_str().unwrap_or("?").to_owned(),
                        path,
                        line: usize::try_from(frame["line"].as_u64().unwrap_or(0)).unwrap_or(0),
                    }
                })
                .collect();
            // The first frame with a source file of the program, not a library's.
            let frames = session.view.frames.iter();
            let own = frames.clone().position(|frame| frame.own);
            let known = || frames.clone().position(|frame| frame.path.is_some());
            session.view.frame = own.or_else(known).unwrap_or(0);
            session.select_frame(session.view.frame);
            session.news.stopped = true;
        }
        Pending::Scopes => {
            let title = t!("debug_panel.watched").into_owned();
            let group = Variable::scope(title, WATCHED.to_owned(), -1);
            session.view.variables.push(group);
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
                session.view.variables.push(row);
                if open {
                    let last = session.view.variables.len() - 1;
                    session.toggle(last);
                }
            }
        }
        Pending::Variables(place) => {
            let rows = body["variables"].as_array().into_iter().flatten();
            add_variables(session, place, rows);
        }
        // Another value can change others too.
        Pending::Change => session.select_frame(session.view.frame),
        Pending::Watch(place) => session.watched(place, Ok(body)),
        Pending::Ask => {
            let value = body["result"].as_str().unwrap_or_default();
            if !value.is_empty() {
                session.write(&format!("{}\n", value.trim_end()), true);
            }
            // It can have changed something.
            session.select_frame(session.view.frame);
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
    let mut rows = session.view.variables.iter();
    let Some(index) = rows.position(|row| row.place == parent && row.expanded) else {
        return;
    };
    let depth = session.view.variables[index].depth + 1;
    let after = session.view.variables.get(index + 1);
    if after.is_some_and(|row| row.depth == depth) {
        // It was opened twice, and the first answer is there.
        return;
    }
    let number = session.view.variables[index].reference;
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
            code: child["code"].as_str().map(str::to_owned),
            failed: false,
        });
    }
    let opened: Vec<String> = rows
        .iter()
        .filter(|row| row.reference != 0 && session.memory.opened.contains(&row.place))
        .map(|row| row.place.clone())
        .collect();
    session.view.variables.splice(index + 1..=index, rows);
    for place in opened {
        let row = session
            .view
            .variables
            .iter()
            .position(|row| row.place == place);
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

fn event(session: &mut Session, message: &Value) {
    let body = &message["body"];
    match message["event"].as_str() {
        Some("initialized") => session.configure(),
        Some("stopped") => {
            let thread = body["threadId"].as_i64().unwrap_or(1);
            session.view.state = State::Stopped {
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
        Some("process") if session.listens => {
            body["name"]
                .as_str()
                .unwrap_or_default()
                .clone_into(&mut session.view.program);
            session.view.met.0 += 1;
        }
        Some("sharing") => {
            let windows = body["windows"].as_array().into_iter().flatten();
            let windows = windows.filter_map(|name| Some(name.as_str()?.to_owned()));
            session.view.sharing = windows.collect();
        }
        Some("stranger") => {
            session.view.stranger = body["path"].as_str().map(str::to_owned);
            session.view.met.1 += 1;
        }
        Some("terminated") => session.view.state = State::Ended(t!("debugger.ended").into_owned()),
        Some("exited") => {
            session.view.state = State::Ended(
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

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_debugger::Tool;
    use neruvik_plugin_api::debuggers;

    /// A session without an adapter: [`stop`] says what it would answer.
    fn session(root: &Path) -> Session {
        let start = Start {
            session: 1,
            root: root.to_path_buf(),
            adapter: Tool::default(),
            launch: json!({}),
            dialect: debuggers::Dialect::default(),
            counted: None,
            listens: false,
            program: "app.py".into(),
            breakpoints: BTreeMap::new(),
            exceptions: Exceptions::default(),
            watches: Vec::new(),
            locale: "en".into(),
        };
        // Nobody reads what is sent.
        Session::new(start, Client::silent())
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
    fn stop(session: &mut Session, locals: &Value) {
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
        assert_eq!(session.view.frame, 1, "the library is not of the project");
        let press = |session: &mut Session, index: usize| {
            let place = session.view.variables[index].place.clone();
            session.press(&place);
        };
        let names = |session: &Session| -> Vec<String> {
            let rows = session.view.variables.iter();
            rows.map(|row| row.name.clone()).collect()
        };
        assert_eq!(
            names(&session),
            ["Watched", "Locals", "cart", "total", "total", "Globals"]
        );
        assert!(session.view.variables.iter().all(|row| !row.changed));
        press(&mut session, 2);
        let items = json!({"variables": [{"name": "items", "value": "[1]"}]});
        answer(
            &mut session,
            |it| matches!(it, Pending::Variables(_)),
            &items,
        );
        assert_eq!(session.view.variables[3].depth, 2);

        session.command("next");
        assert!(session.view.variables.is_empty() && session.view.state == State::Running);
        stop(&mut session, &locals("2.5"));
        let changed: Vec<bool> = session
            .view
            .variables
            .iter()
            .map(|row| row.changed)
            .collect();
        assert_eq!(changed, [false, false, false, true, false, false]);
        assert!(session.view.variables[2].expanded, "it was open before");
        answer(
            &mut session,
            |it| matches!(it, Pending::Variables(_)),
            &items,
        );
        assert!(!session.view.variables[3].changed);

        // The locals stay folded too.
        press(&mut session, 1);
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
        assert!(!session.view.variables[1].expanded);
    }

    #[test]
    fn what_the_editor_cleared_is_told_again() {
        let root = std::env::temp_dir();
        let mut session = session(&root);
        let locals = json!([{"name": "n", "value": "1", "type": "int"}]);
        stop(&mut session, &locals);
        let first = session.update().expect("a stop");
        assert!(first.stopped && first.frames.is_some());
        assert_eq!(session.update(), None);
        session.act(1, Action::Command("next".into()));
        // It stops at the same place with the same values.
        stop(&mut session, &locals);
        let second = session.update().expect("another stop");
        assert_eq!(second.act, 1);
        assert_eq!(second.frames, first.frames);
        assert_eq!(second.variables, first.variables);
    }
}
