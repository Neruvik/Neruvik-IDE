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
        page: usize,
    },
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
type Answer = Result<Result<Value, String>, Lost>;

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
    /// The lines to set once Xdebug listens again.
    waiting: HashMap<PathBuf, Vec<u64>>,
    references: Vec<Reference>,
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
        references: Vec::new(),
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
                // Not a part of the protocol, which has no word for it.
                self.answer(request, &json!({"supportsPauseRequest": false}));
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
                let lines = arguments["breakpoints"].as_array().into_iter().flatten();
                let lines = lines.filter_map(|one| one["line"].as_u64()).collect();
                self.waiting.insert(file, lines);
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
                self.set_breakpoints()?;
                let message = packet.child("message");
                let exception = message.map_or("", |message| message.attribute("exception"));
                let reason = if !exception.is_empty() {
                    "exception"
                } else if packet.child("breakpoint").is_some() {
                    "breakpoint"
                } else {
                    "step"
                };
                self.event("stopped", &json!({"reason": reason, "threadId": 1}));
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
        self.phase = Phase::Running;
        self.send(&Command::new(command)).map(|_| ())
    }

    /// Replaces the breakpoints of the files that have changed.
    fn set_breakpoints(&mut self) -> Result<(), Lost> {
        for (file, lines) in std::mem::take(&mut self.waiting) {
            for id in self.breakpoints.remove(&file).unwrap_or_default() {
                self.ask(&Command::new("breakpoint_remove").with('d', id))?;
            }
            // Xdebug knows a file by its real path.
            let real = dunce::canonicalize(&file).unwrap_or_else(|_| file.clone());
            let Ok(uri) = url::Url::from_file_path(real) else {
                continue;
            };
            let mut ids = Vec::new();
            for line in lines {
                let command = Command::new("breakpoint_set").with('t', "line");
                let answer = self.ask(&command.with('f', &uri).with('n', line))?;
                match answer.attribute("id") {
                    "" => {}
                    id => ids.push(id.to_owned()),
                }
            }
            self.breakpoints.insert(file, ids);
        }
        Ok(())
    }

    fn stack(&mut self, _: &Value) -> Answer {
        let answer = self.ask(&Command::new("stack_get"))?;
        if let Some(error) = answer.error() {
            return Ok(Err(error));
        }
        let frames: Vec<Value> = answer
            .all("stack")
            .map(|frame| {
                let mut row = json!({
                    // The editor takes 0 for none.
                    "id": frame.number("level") + 1,
                    "name": frame.attribute("where"),
                    "line": frame.number("lineno"),
                });
                // Code from `eval` has no file.
                let path = url::Url::parse(frame.attribute("filename")).ok();
                if let Some(path) = path.and_then(|uri| uri.to_file_path().ok()) {
                    row["source"] = json!({"path": path});
                }
                row
            })
            .collect();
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
        }
        Ok(Ok(json!({"scopes": scopes})))
    }

    /// The number for something that can be opened.
    fn refer(&mut self, reference: Reference) -> usize {
        self.references.push(reference);
        self.references.len()
    }

    fn variables(&mut self, arguments: &Value) -> Answer {
        let reference = self.references.get(index(&arguments["variablesReference"]));
        let Some(reference) = reference.cloned() else {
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
        for property in parent.all("property") {
            let children = property.attribute("children") == "1";
            let reference = if children {
                self.refer(Reference::Property {
                    depth,
                    context: context.clone(),
                    name: property.part("fullname"),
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
        if let Reference::Property { name, page, .. } = reference {
            let seen = (page + 1) * PAGE;
            let left = parent.number("numchildren").saturating_sub(seen);
            if left > 0 {
                let page = page + 1;
                let reference = self.refer(Reference::Property {
                    depth,
                    context,
                    name,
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
