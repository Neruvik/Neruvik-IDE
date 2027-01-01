//! PHP under Xdebug 3, which connects to the editor by itself and speaks `DBGp`.
//!
//! The rest of the debugger knows only the Debug Adapter Protocol, so a thread stands between
//! them as the adapter: it starts PHP, waits for Xdebug and translates.
//!
//! Xdebug reads nothing while the program runs. What is asked meanwhile, such as a new
//! breakpoint, waits until the program stops.

use super::Client;
use super::dbgp::{self, Command, Element};
use crate::i18n::plural;
use crate::{Context, workspace};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, Read, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// How often it looks whether the program has ended.
const TICK: Duration = Duration::from_millis(100);
/// Xdebug answers at once while the program is stopped.
const PATIENCE: Duration = Duration::from_secs(20);
/// The last output of a program that has ended.
const DRAIN: Duration = Duration::from_millis(500);
/// Children of an array or an object in one answer.
const PAGE: usize = 100;
/// The bytes of a text that are read.
const TEXT: usize = 4096;

enum Event {
    /// From the editor.
    Request(Value),
    /// The editor does not want to know more.
    Gone,
    Connected(TcpStream),
    Packet(Element),
    /// Xdebug has closed the connection.
    Closed,
    Output(String),
    OutputEnded,
}

/// What a number that the editor got for a row stands for.
#[derive(Clone, Debug)]
enum Reference {
    Context {
        depth: usize,
        context: String,
    },
    Property {
        depth: usize,
        context: String,
        name: String,
        /// It is an object, and not an array.
        object: bool,
        page: usize,
    },
}

/// Where a value is, to change it.
#[derive(Clone, Debug)]
struct Spot {
    depth: usize,
    context: String,
    /// The expression that stands for it in its function.
    name: String,
    /// The object that it is a property of.
    owner: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// PHP starts, and Xdebug has not connected yet.
    Starting,
    Stopped,
    Running,
    Ended,
}

/// An error that ends the session: the connection is gone, or the editor is.
struct Lost;

/// What the editor asked for, or why Xdebug does not say it.
type Answered = Result<Value, String>;
type Answer = Result<Answered, Lost>;

struct Bridge {
    root: PathBuf,
    events: Receiver<Event>,
    /// For the threads that wait for something.
    sender: Sender<Event>,
    /// What came while an answer was awaited.
    later: VecDeque<Event>,
    messages: Sender<Value>,
    ctx: Context,
    child: Option<Child>,
    /// The output of the program has not ended.
    writes: bool,
    socket: Option<TcpStream>,
    /// Gone with the session, so that nobody waits for Xdebug any more.
    alive: Arc<()>,
    number: u32,
    phase: Phase,
    /// The IDs that Xdebug gave, by the file.
    breakpoints: HashMap<PathBuf, Vec<String>>,
    /// What to set once Xdebug listens again, as the editor asked for it.
    waiting: HashMap<PathBuf, Vec<Value>>,
    /// The texts of the breakpoints that print in place of a stop, by their IDs.
    logs: HashMap<String, String>,
    /// The IDs of the breakpoints for exceptions, and the names of those to set.
    exceptions: Vec<String>,
    wanted: Option<Vec<String>>,
    /// How the program went on.
    going: &'static str,
    /// How many functions the call stack has.
    frames: usize,
    /// Where the program ended because of an exception, which leaves no call stack.
    fatal: Option<Value>,
    references: Vec<Reference>,
    /// The values that were shown, by the number of what they are in and their names.
    spots: HashMap<(usize, String), Spot>,
}

/// The adapter for the PHP programs of a project.
pub(super) fn client(root: &Path, ctx: &Context) -> Client {
    connect(root, ctx, None)
}

/// The same, with a connection that is there already.
fn connect(root: &Path, ctx: &Context, socket: Option<TcpStream>) -> Client {
    let (input, requests) = mpsc::sync_channel::<String>(64);
    let (sender, events) = mpsc::channel();
    let (messages, answers) = mpsc::channel();
    let editor = sender.clone();
    thread::spawn(move || {
        while let Ok(request) = requests.recv() {
            let request = serde_json::from_str(&request).unwrap_or_default();
            if editor.send(Event::Request(request)).is_err() {
                return;
            }
        }
        let _ = editor.send(Event::Gone);
    });
    let mut bridge = Bridge {
        root: root.to_path_buf(),
        events,
        sender,
        later: VecDeque::new(),
        messages,
        ctx: ctx.clone(),
        child: None,
        writes: false,
        socket: None,
        alive: Arc::new(()),
        number: 0,
        phase: Phase::Starting,
        breakpoints: HashMap::new(),
        waiting: HashMap::new(),
        logs: HashMap::new(),
        exceptions: Vec::new(),
        wanted: None,
        going: "run",
        frames: 0,
        fatal: None,
        references: Vec::new(),
        spots: HashMap::new(),
    };
    if let Some(socket) = socket {
        bridge.connected(socket);
    }
    let tools = workspace::tools_dir();
    thread::spawn(move || {
        workspace::set_tools_dir(tools);
        let _: Result<(), Lost> = bridge.work();
        bridge.close();
    });
    Client {
        child: None,
        input,
        messages: answers,
        seq: 0,
    }
}

impl Bridge {
    fn work(&mut self) -> Result<(), Lost> {
        while self.phase != Phase::Ended {
            let event = match self.later.pop_front() {
                Some(event) => Ok(event),
                None => self.events.recv_timeout(TICK),
            };
            match event {
                Ok(event) => self.handle(event)?,
                Err(RecvTimeoutError::Timeout) => self.look_after(),
                Err(RecvTimeoutError::Disconnected) => return Err(Lost),
            }
        }
        Ok(())
    }

    fn handle(&mut self, event: Event) -> Result<(), Lost> {
        match event {
            Event::Request(request) => return self.request(&request),
            Event::Gone => return Err(Lost),
            Event::Connected(socket) => self.connected(socket),
            Event::Packet(packet) => return self.packet(&packet),
            Event::Closed => {
                self.socket = None;
                if self.child.is_none() {
                    self.event("terminated", &json!({}));
                    self.phase = Phase::Ended;
                }
            }
            Event::Output(text) => {
                self.event("output", &json!({"category": "stdout", "output": text}));
            }
            Event::OutputEnded => self.writes = false,
        }
        Ok(())
    }

    // To the editor.

    fn say(&self, message: Value) {
        let _ = self.messages.send(message);
        self.ctx.request_repaint();
    }

    fn event(&self, event: &str, body: &Value) {
        self.say(json!({"type": "event", "event": event, "body": body}));
    }

    fn answer(&self, request: &Value, body: &Value) {
        self.say(json!({"type": "response", "request_seq": request["seq"],
            "command": request["command"], "success": true, "body": body}));
    }

    fn refuse(&self, request: &Value, message: &str) {
        self.say(json!({"type": "response", "request_seq": request["seq"],
            "command": request["command"], "success": false, "message": message,
            // It needs no words about an adapter.
            "body": {"whole": true}}));
    }

    /// What the editor asks for.
    fn request(&mut self, request: &Value) -> Result<(), Lost> {
        let arguments = &request["arguments"];
        match request["command"].as_str().unwrap_or_default() {
            "initialize" => {
                let filters = ["all", "uncaught", "errors"].map(|it| json!({"filter": it}));
                let body = json!({
                    "supportsSetVariable": true,
                    "supportsExceptionFilterOptions": true,
                    "exceptionBreakpointFilters": filters,
                    // Not a part of the protocol, which has no words for them.
                    "supportsPauseRequest": false,
                    "language": "php",
                });
                self.answer(request, &body);
            }
            "launch" => match self.launch(arguments) {
                Ok(()) => self.answer(request, &json!({})),
                Err(reason) => {
                    self.refuse(request, &reason);
                    self.phase = Phase::Ended;
                }
            },
            "setBreakpoints" => {
                let file = PathBuf::from(arguments["source"]["path"].as_str().unwrap_or_default());
                let lines = arguments["breakpoints"].as_array().cloned();
                self.waiting.insert(file, lines.unwrap_or_default());
                if self.phase == Phase::Stopped {
                    self.set_breakpoints()?;
                }
                self.answer(request, &json!({}));
            }
            "setExceptionBreakpoints" => {
                self.wanted = Some(exception_names(arguments));
                if self.phase == Phase::Stopped {
                    self.set_breakpoints()?;
                }
                self.answer(request, &json!({}));
            }
            "configurationDone" => {
                self.answer(request, &json!({}));
                self.go_on("run")?;
            }
            "continue" => self.step(request, "run")?,
            "next" => self.step(request, "step_over")?,
            "stepIn" => self.step(request, "step_into")?,
            "stepOut" => self.step(request, "step_out")?,
            "stackTrace" => self.when_stopped(request, Self::stack)?,
            "scopes" => self.when_stopped(request, Self::scopes)?,
            "variables" => self.when_stopped(request, Self::variables)?,
            "setVariable" => self.when_stopped(request, Self::set_variable)?,
            "disconnect" => {
                self.answer(request, &json!({}));
                return Err(Lost);
            }
            _ => self.refuse(request, &t!("debugger.unsupported")),
        }
        Ok(())
    }

    fn when_stopped(
        &mut self,
        request: &Value,
        ask: fn(&mut Self, &Value) -> Answer,
    ) -> Result<(), Lost> {
        if self.phase != Phase::Stopped {
            self.refuse(request, &t!("debugger.unsupported"));
            return Ok(());
        }
        match ask(self, &request["arguments"])? {
            Ok(body) => self.answer(request, &body),
            Err(reason) => self.refuse(request, &reason),
        }
        Ok(())
    }

    // The program.

    /// Starts PHP with Xdebug, which connects to a port that only this session has.
    fn launch(&mut self, arguments: &Value) -> Result<(), String> {
        let extension = find_xdebug(&self.root)?;
        let failed = |error| t!("debugger.error.php", error = error).into_owned();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        // One pipe keeps the order of errors and the rest.
        let (output, writer) = std::io::pipe().map_err(failed)?;
        let both = writer.try_clone().map_err(failed)?;
        let mut command = php(&self.root, extension);
        command
            .args(["-d", "xdebug.start_with_request=yes"])
            .args(["-d", "xdebug.discover_client_host=0"])
            .args(["-d", "xdebug.client_host=127.0.0.1"])
            .arg("-d")
            .arg(format!("xdebug.client_port={port}"))
            .arg(arguments["program"].as_str().unwrap_or_default())
            // These win over the options.
            .env("XDEBUG_MODE", "debug")
            .env_remove("XDEBUG_CONFIG")
            .stdin(Stdio::null())
            .stdout(both)
            .stderr(writer);
        listener.set_nonblocking(true).map_err(failed)?;
        let child = command.spawn().map_err(failed)?;
        // Its ends of the pipe would keep the output open.
        drop(command);
        self.follow(output);
        self.child = Some(child);
        let sender = self.sender.clone();
        let alive = Arc::downgrade(&self.alive);
        // One connection. A copy of the process would wait for ever for an answer to the next
        // one, and without a listener it goes on.
        thread::spawn(move || {
            while alive.strong_count() > 0 {
                match listener.accept() {
                    Ok((socket, _)) => {
                        let _ = sender.send(Event::Connected(socket));
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(TICK / 5);
                    }
                    Err(_) => return,
                }
            }
        });
        Ok(())
    }

    fn follow(&mut self, mut output: impl Read + Send + 'static) {
        self.writes = true;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let mut bytes = [0; 8192];
            // The start of a letter whose other bytes have not come yet.
            let mut rest = Vec::new();
            while let Ok(read @ 1..) = output.read(&mut bytes) {
                rest.extend_from_slice(&bytes[..read]);
                let whole = whole_letters(&rest);
                let text = String::from_utf8_lossy(&rest[..whole]).into_owned();
                rest.drain(..whole);
                if sender.send(Event::Output(text)).is_err() {
                    return;
                }
            }
            let text = String::from_utf8_lossy(&rest).into_owned();
            let _ = sender.send(Event::Output(text));
            let _ = sender.send(Event::OutputEnded);
        });
    }

    fn connected(&mut self, socket: TcpStream) {
        let reading = socket
            .set_nonblocking(false)
            .and_then(|()| socket.try_clone());
        let Ok(reading) = reading else {
            return;
        };
        let _ = socket.set_nodelay(true);
        self.socket = Some(socket);
        let sender = self.sender.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(reading);
            while let Ok(Some(packet)) = dbgp::read(&mut reader) {
                if sender.send(Event::Packet(packet)).is_err() {
                    return;
                }
            }
            let _ = sender.send(Event::Closed);
        });
    }

    /// Ends the session when the program has ended.
    fn look_after(&mut self) {
        let Some(child) = &mut self.child else {
            return;
        };
        let Ok(Some(status)) = child.try_wait() else {
            return;
        };
        let end = Instant::now() + DRAIN;
        while self.writes && Instant::now() < end {
            match self.events.recv_timeout(TICK) {
                Ok(Event::OutputEnded) => self.writes = false,
                Ok(Event::Output(text)) => {
                    self.event("output", &json!({"category": "stdout", "output": text}));
                }
                Ok(Event::Gone) => break,
                _ => {}
            }
        }
        // A signal leaves no code.
        match status.code() {
            Some(code) => self.event("exited", &json!({"exitCode": code})),
            None => self.event("terminated", &json!({})),
        }
        self.phase = Phase::Ended;
    }

    fn close(&mut self) {
        self.socket = None;
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    // Xdebug.

    fn send(&mut self, command: &Command) -> Result<u32, Lost> {
        self.number += 1;
        let socket = self.socket.as_mut().ok_or(Lost)?;
        let sent = socket.write_all(&command.bytes(self.number));
        sent.map_err(|_| Lost)?;
        Ok(self.number)
    }

    /// Asks Xdebug while the program is stopped. What else comes until the answer waits.
    fn ask(&mut self, command: &Command) -> Result<Element, Lost> {
        let number = self.send(command)?.to_string();
        let end = Instant::now() + PATIENCE;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left).map_err(|_| Lost)? {
                Event::Packet(packet) if packet.attribute("transaction_id") == number => {
                    return Ok(packet);
                }
                Event::Gone | Event::Closed => return Err(Lost),
                other => self.later.push_back(other),
            }
        }
    }

    /// What Xdebug says by itself: that it is there, and that the program has stopped.
    fn packet(&mut self, packet: &Element) -> Result<(), Lost> {
        if packet.name == "init" {
            let depth = [("max_depth", 1), ("max_children", PAGE), ("max_data", TEXT)];
            // Older versions do not know all of these, which changes little.
            let wishes = [
                "extended_properties",
                "show_hidden",
                "breakpoint_details",
                // A breakpoint in a line without code moves to the next one that has some.
                "resolved_breakpoints",
            ];
            for (name, value) in depth.into_iter().chain(wishes.map(|name| (name, 1))) {
                self.ask(&Command::new("feature_set").with('n', name).with('v', value))?;
            }
            self.phase = Phase::Stopped;
            self.event("initialized", &json!({}));
            return Ok(());
        }
        match packet.attribute("status") {
            "break" if self.phase == Phase::Running => {
                self.phase = Phase::Stopped;
                return self.stopped(packet);
            }
            // The script is done. It ends once it may go on.
            "stopping" if self.phase == Phase::Running => {
                self.send(&Command::new("run"))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn step(&mut self, request: &Value, command: &'static str) -> Result<(), Lost> {
        if self.phase != Phase::Stopped {
            self.refuse(request, &t!("debugger.unsupported"));
            return Ok(());
        }
        self.answer(request, &json!({}));
        self.go_on(command)
    }

    fn go_on(&mut self, command: &'static str) -> Result<(), Lost> {
        self.references.clear();
        self.spots.clear();
        self.fatal = None;
        self.going = command;
        self.phase = Phase::Running;
        self.send(&Command::new(command)).map(|_| ())
    }

    /// Replaces the breakpoints of the files that have changed.
    fn set_breakpoints(&mut self) -> Result<(), Lost> {
        for (file, lines) in std::mem::take(&mut self.waiting) {
            for id in self.breakpoints.remove(&file).unwrap_or_default() {
                self.logs.remove(&id);
                self.ask(&Command::new("breakpoint_remove").with('d', id))?;
            }
            // Xdebug knows a file by its real path.
            let real = dunce::canonicalize(&file).unwrap_or_else(|_| file.clone());
            let Ok(uri) = url::Url::from_file_path(real) else {
                continue;
            };
            let mut ids = Vec::new();
            for one in &lines {
                let id = self.set_breakpoint(&uri, one)?;
                if let Some(log) = one["logMessage"].as_str() {
                    self.logs.insert(id.clone(), log.to_owned());
                }
                ids.push(id);
            }
            self.breakpoints.insert(file, ids);
        }
        if let Some(names) = self.wanted.take() {
            for id in std::mem::take(&mut self.exceptions) {
                self.ask(&Command::new("breakpoint_remove").with('d', id))?;
            }
            for name in names {
                let command = Command::new("breakpoint_set").with('t', "exception");
                let answer = self.ask(&command.with('x', name))?;
                self.exceptions.push(answer.attribute("id").to_owned());
            }
        }
        Ok(())
    }

    /// Sets a breakpoint of a line. The ID that Xdebug gives it.
    fn set_breakpoint(&mut self, uri: &url::Url, one: &Value) -> Result<String, Lost> {
        let line = one["line"].as_u64().unwrap_or(1);
        let condition = one["condition"].as_str().unwrap_or_default().trim();
        let kind = if condition.is_empty() {
            "line"
        } else {
            "conditional"
        };
        let command = Command::new("breakpoint_set").with('t', kind);
        let mut command = command.with('f', uri).with('n', line);
        let hits = one["hitCondition"].as_str().unwrap_or_default();
        let digits = hits.find(|letter: char| letter.is_ascii_digit());
        if let Some((sign, count)) = digits.map(|at| hits.split_at(at)) {
            command = command.with('h', count).with('o', sign);
        }
        if !condition.is_empty() {
            // Xdebug passes a condition that it cannot read, and says nothing.
            let check = format!("(function () {{ return ({condition}); }}) && true");
            if let Err(reason) = self.evaluate(&check)? {
                let text = t!(
                    "debugger.php.condition",
                    place = format!("{}:{line}", last_part(uri)),
                    condition = condition,
                    reason = reason
                );
                self.event("output", &json!({"output": format!("{text}\n")}));
            }
            command = command.data(condition);
        }
        let answer = self.ask(&command)?;
        Ok(answer.attribute("id").to_owned())
    }

    /// The program has stopped: the editor shows it, unless the breakpoint only prints.
    fn stopped(&mut self, packet: &Element) -> Result<(), Lost> {
        self.set_breakpoints()?;
        let breakpoint = packet.child("breakpoint");
        let log = breakpoint.and_then(|it| self.logs.get(it.attribute("id")));
        if let Some(log) = log.cloned() {
            let text = self.printed(&log)?;
            self.event("output", &json!({"output": format!("{text}\n")}));
            // A step that comes to the line ends there.
            if self.going == "run" {
                return self.go_on("run");
            }
        }
        let message = packet.child("message");
        let exception = message.map_or("", |message| message.attribute("exception"));
        let mut body = json!({"reason": "step", "threadId": 1});
        if let Some(message) = message.filter(|_| !exception.is_empty()) {
            let text = message.text();
            body["reason"] = json!("exception");
            body["text"] = if exception == FATAL {
                json!(text.lines().next().unwrap_or_default())
            } else {
                json!(format!("{exception}: {text}"))
            };
            let mut frame = json!({"id": 1, "name": "{main}", "line": message.number("lineno")});
            add_source(&mut frame, message.attribute("filename"));
            self.fatal = (exception == FATAL).then_some(frame);
        } else if breakpoint.is_some() {
            body["reason"] = json!("breakpoint");
        }
        self.event("stopped", &body);
        Ok(())
    }

    /// The text of a breakpoint with the values of the expressions in braces.
    fn printed(&mut self, log: &str) -> Result<String, Lost> {
        let mut text = String::new();
        let mut rest = log;
        while let Some(start) = rest.find('{') {
            let (before, from) = rest.split_at(start);
            text.push_str(before);
            let Some(end) = closing(from) else {
                rest = from;
                break;
            };
            match self.evaluate(&from[1..end])? {
                Ok(value) if value.attribute("type") == "string" => text.push_str(&value.text()),
                Ok(value) => text.push_str(&shown(&value).0),
                Err(reason) => text.push_str(&format!("{{{reason}}}")),
            }
            rest = &from[end + 1..];
        }
        text.push_str(rest);
        Ok(text)
    }

    /// The value of an expression in the function where the program is.
    fn evaluate(&mut self, expression: &str) -> Result<Result<Element, String>, Lost> {
        let answer = self.ask(&Command::new("eval").data(expression))?;
        if let Some(error) = answer.error() {
            return Ok(Err(error));
        }
        let value = answer.child("property").cloned();
        Ok(Ok(value.unwrap_or_default()))
    }

    fn stack(&mut self, _: &Value) -> Answer {
        let answer = self.ask(&Command::new("stack_get"))?;
        if let Some(error) = answer.error() {
            return Ok(Err(error));
        }
        let mut frames: Vec<Value> = answer
            .all("stack")
            .map(|frame| {
                let mut row = json!({
                    // The editor takes 0 for none.
                    "id": frame.number("level") + 1,
                    "name": frame.attribute("where"),
                    "line": frame.number("lineno"),
                });
                add_source(&mut row, frame.attribute("filename"));
                row
            })
            .collect();
        self.frames = frames.len();
        // The functions are gone by then, and only the error knows its line.
        if let Some(fatal) = self.fatal.clone() {
            frames = vec![fatal];
        }
        Ok(Ok(json!({"stackFrames": frames})))
    }

    fn scopes(&mut self, arguments: &Value) -> Answer {
        let depth = index(&arguments["frameId"]);
        let answer = self.ask(&Command::new("context_names").with('d', depth))?;
        if let Some(error) = answer.error() {
            return Ok(Err(error));
        }
        let mut scopes = Vec::new();
        for context in answer.all("context") {
            let id = context.attribute("id").to_owned();
            let locals = id == "0";
            let reference = self.refer(Reference::Context { depth, context: id });
            scopes.push(
                json!({"name": context.attribute("name"), "expensive": !locals,
                "variablesReference": reference}),
            );
            // The variables of the main script are the global ones.
            let main = self.frames.saturating_sub(1);
            if locals && depth < main {
                let context = "0".to_owned();
                let reference = self.refer(Reference::Context {
                    depth: main,
                    context,
                });
                scopes.push(json!({"name": "Globals", "expensive": true,
                    "variablesReference": reference}));
            }
        }
        Ok(Ok(json!({"scopes": scopes})))
    }

    /// The number for something that can be opened.
    fn refer(&mut self, reference: Reference) -> usize {
        self.references.push(reference);
        self.references.len()
    }

    fn variables(&mut self, arguments: &Value) -> Answer {
        let number = index(&arguments["variablesReference"]);
        let Some(reference) = self.references.get(number).cloned() else {
            return Ok(Ok(json!({"variables": []})));
        };
        let (depth, context) = match &reference {
            Reference::Context { depth, context } | Reference::Property { depth, context, .. } => {
                (*depth, context.clone())
            }
        };
        let command = match &reference {
            Reference::Context { .. } => Command::new("context_get"),
            Reference::Property { name, page, .. } => {
                Command::new("property_get").with('n', name).with('p', page)
            }
        };
        let answer = self.ask(&command.with('d', depth).with('c', &context))?;
        if let Some(error) = answer.error() {
            return Ok(Err(error));
        }
        let parent = match &reference {
            Reference::Context { .. } => &answer,
            Reference::Property { .. } => answer.child("property").unwrap_or(&answer),
        };
        let mut rows = Vec::new();
        let owner = match &reference {
            Reference::Property {
                object: true, name, ..
            } => Some(name.clone()),
            _ => None,
        };
        for property in parent.all("property") {
            let children = property.attribute("children") == "1";
            let spot = Spot {
                depth,
                context: context.clone(),
                name: property.part("fullname"),
                owner: owner.clone(),
            };
            self.spots.insert((number, property.part("name")), spot);
            let reference = if children {
                self.refer(Reference::Property {
                    depth,
                    context: context.clone(),
                    name: property.part("fullname"),
                    object: property.attribute("type") == "object",
                    page: 0,
                })
            } else {
                0
            };
            let (value, kind) = shown(property);
            rows.push(
                json!({"name": property.part("name"), "value": value, "type": kind,
                "variablesReference": reference}),
            );
        }
        if let Reference::Property {
            name, object, page, ..
        } = reference
        {
            let seen = (page + 1) * PAGE;
            let left = parent.number("numchildren").saturating_sub(seen);
            if left > 0 {
                let page = page + 1;
                let reference = self.refer(Reference::Property {
                    depth,
                    context,
                    name,
                    object,
                    page,
                });
                rows.push(
                    json!({"name": "\u{2026}", "value": plural("debugger.php.more", left),
                    "variablesReference": reference}),
                );
            }
        }
        Ok(Ok(json!({"variables": rows})))
    }
}

impl Bridge {
    /// Gives a variable the value of an expression.
    fn set_variable(&mut self, arguments: &Value) -> Answer {
        let number = index(&arguments["variablesReference"]);
        let name = arguments["name"].as_str().unwrap_or_default().to_owned();
        let value = arguments["value"].as_str().unwrap_or_default();
        let value = value.trim().trim_end_matches(';');
        let constant = || Ok(Err(t!("debugger.php.constant").into_owned()));
        let Some(spot) = self.spots.get(&(number, name.clone())).cloned() else {
            return constant();
        };
        if !spot.name.starts_with('$') || spot.name == "$this" {
            return constant();
        }
        let global = spot.context == "0" && spot.depth > 0 && spot.depth + 1 == self.frames;
        if spot.context == "0" && spot.depth > 0 && !global {
            return self.set_far(&spot, value);
        }
        let place = |name: &str| {
            if global {
                in_globals(name)
            } else {
                name.into()
            }
        };
        let first = self.evaluate(&format!("{} = ({value})", place(&spot.name)))?;
        let (Err(reason), Some(owner)) = (&first, &spot.owner) else {
            return Ok(first.map(|_| json!({})));
        };
        // A private property can only be changed from inside of its class.
        let quoted = name.replace('\\', "\\\\").replace('\'', "\\'");
        let inside = format!("(function ($value) {{ $this->{{'{quoted}'}} = $value; }})");
        let call = format!("{inside}->call({}, ({value}))", place(owner));
        let second = self.evaluate(&call)?;
        Ok(second.map(|_| json!({})).map_err(|_| reason.clone()))
    }

    /// The same in a function that waits for another one. Xdebug evaluates only in the last one,
    /// so the value cannot have variables, and it has to be a simple one.
    fn set_far(&mut self, spot: &Spot, value: &str) -> Answer {
        let far = || Ok(Err(t!("debugger.php.far").into_owned()));
        if value.contains('$') {
            return far();
        }
        let value = match self.evaluate(value)? {
            Ok(value) => value,
            Err(reason) => return Ok(Err(reason)),
        };
        let kind = value.attribute("type");
        if !matches!(kind, "int" | "float" | "string" | "bool") {
            return far();
        }
        let command = Command::new("property_set").with('d', spot.depth);
        let command = command.with('n', &spot.name).with('t', kind);
        let answer = self.ask(&command.data(&value.text()))?;
        Ok(match answer.error() {
            Some(reason) => Err(reason),
            None if answer.attribute("success") == "1" => Ok(json!({})),
            None => Err(t!("debugger.php.far").into_owned()),
        })
    }
}

/// What Xdebug calls an error that ends the program, such as an exception that nobody catches.
const FATAL: &str = "Fatal error";

/// The exceptions and errors to stop at, as Xdebug names them.
fn exception_names(arguments: &Value) -> Vec<String> {
    let filters = arguments["filters"].as_array().into_iter().flatten();
    let mut names: Vec<String> = filters
        .filter_map(Value::as_str)
        .flat_map(|filter| match filter {
            "all" => &["*"][..],
            "uncaught" => &[FATAL],
            "errors" => &["Warning", "Notice", "Deprecated", "Recoverable fatal error"],
            _ => &[],
        })
        .map(|name| (*name).to_owned())
        .collect();
    let options = arguments["filterOptions"].as_array().into_iter().flatten();
    for classes in options.filter_map(|option| option["condition"].as_str()) {
        let classes = classes.split(',').map(str::trim);
        names.extend(classes.map(|class| class.trim_start_matches('\\').to_owned()));
    }
    names
}

/// `$rate["a"]` as `$GLOBALS['rate']["a"]`.
fn in_globals(name: &str) -> String {
    let bare = name.strip_prefix('$').unwrap_or(name);
    let end = bare.find(['[', '-', ':']);
    let (variable, rest) = bare.split_at(end.unwrap_or(bare.len()));
    format!("$GLOBALS['{variable}']{rest}")
}

/// Where the brace that the text starts with is closed.
fn closing(text: &str) -> Option<usize> {
    let mut open = 0_usize;
    text.char_indices().find_map(|(at, letter)| {
        match letter {
            '{' => open += 1,
            '}' => open -= 1,
            _ => {}
        }
        (open == 0).then_some(at)
    })
}

fn last_part(uri: &url::Url) -> String {
    let path = uri.to_file_path().unwrap_or_default();
    crate::name(&path)
}

/// Adds the file to a frame. Code from `eval` has none.
fn add_source(frame: &mut Value, uri: &str) {
    let path = url::Url::parse(uri).ok();
    if let Some(path) = path.and_then(|uri| uri.to_file_path().ok()) {
        frame["source"] = json!({"path": path});
    }
}

/// The place in a list of a number that starts at 1.
fn index(number: &Value) -> usize {
    let number = number.as_u64().and_then(|number| number.try_into().ok());
    number.unwrap_or(0_usize).saturating_sub(1)
}

/// The value of a property and its type.
fn shown(property: &Element) -> (String, String) {
    let kind = property.attribute("type");
    let count = property.number("numchildren");
    let text = || match property.child("value") {
        Some(value) => value.text(),
        None => property.text(),
    };
    let value = match kind {
        "null" => "null".to_owned(),
        "bool" if text() == "1" => "true".to_owned(),
        "bool" => "false".to_owned(),
        "string" => {
            let text = text();
            let cut = property.number("size") > TEXT;
            let more = if cut { "\u{2026}" } else { "" };
            format!("\"{text}{more}\"")
        }
        "array" => plural("debugger.php.elements", count),
        "object" => {
            let class = property.part("classname");
            return (plural("debugger.php.fields", count), class);
        }
        "uninitialized" => t!("debugger.php.uninitialized").into_owned(),
        _ => text(),
    };
    let kind = if kind == "uninitialized" { "" } else { kind };
    (value, kind.to_owned())
}

/// How many of the bytes are whole letters. Wrong bytes count too.
fn whole_letters(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => bytes.len(),
    }
}

fn php(root: &Path, extension: bool) -> std::process::Command {
    let mut command = workspace::tool("php");
    command.current_dir(root);
    if extension {
        command.args(["-d", "zend_extension=xdebug"]);
    }
    command
}

/// Whether PHP has to be told to load Xdebug, which can be installed and not turned on.
fn find_xdebug(root: &Path) -> Result<bool, String> {
    for extension in [false, true] {
        let output = php(root, extension)
            .args(["-r", "echo 'xdebug=', phpversion('xdebug');"])
            .env("XDEBUG_MODE", "off")
            .stdin(Stdio::null())
            .output();
        let output = output.map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                t!("debugger.error.no_php").into_owned()
            } else {
                t!("debugger.error.php", error = error).into_owned()
            }
        })?;
        let output = String::from_utf8_lossy(&output.stdout).into_owned();
        let version = output.rsplit_once("xdebug=").map_or("", |(_, rest)| rest);
        let major = version.split('.').next().unwrap_or_default();
        match major.trim().parse::<u32>() {
            Ok(3..) => return Ok(extension),
            Ok(_) => {
                let version = version.trim();
                return Err(t!("debugger.error.old_xdebug", version = version).into_owned());
            }
            Err(_) => {}
        }
    }
    Err(t!("debugger.error.no_xdebug").into_owned())
}

#[cfg(test)]
mod tests;
