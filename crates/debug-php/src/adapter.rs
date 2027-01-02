//! PHP under Xdebug 3, which connects to the editor by itself and speaks `DBGp`.
//!
//! Neruvik knows only the Debug Adapter Protocol, so this stands between them as the adapter: it
//! starts PHP, waits for Xdebug and translates.
//!
//! Xdebug reads nothing while the program runs. What is asked meanwhile, such as a new
//! breakpoint, waits until the program stops.

mod dbgp;
mod places;
mod window;

use crate::exchange::{Bid, Claim};
pub(crate) use dbgp::{Command, Element, encoded, packet};
use neruvik_plugin_sdk::debuggers::adapter;
use neruvik_plugin_sdk::paths::PathMap;
use places::{Place, Remote, is_path, last_name, remote_uri};
pub(crate) use places::{is_near, remote_path};
use rust_i18n::t;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};
use window::Window;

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

/// The plugins of run targets ask programs such as Docker.
const PATHS: Duration = Duration::from_secs(10);

/// Where Xdebug connects by itself.
pub const PORT: u16 = 9003;
/// Xdebug can be installed, and not turned on.
pub const LOAD: [&str; 2] = ["-d", "zend_extension=xdebug"];

/// How deep the values of an expression can be opened.
const DEEP: usize = 4;

enum Event {
    /// From the editor.
    Request(Value),
    /// The editor does not want to know more.
    Gone,
    Connected(TcpStream),
    /// What the process with the port says.
    Exchange(Value),
    /// That process is gone.
    Alone,
    /// What came from a connection, by its number.
    Packet(u32, Element),
    /// Xdebug has closed it.
    Closed(u32),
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
    /// What is in the value of an expression. Xdebug does not keep it, so it came at once.
    Known(Vec<Element>),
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
}

/// An error that ends the session: the connection is gone, or the editor is.
struct Lost;

/// What the editor asked for, or why Xdebug does not say it.
type Answered = Result<Value, String>;
type Answer = Result<Answered, Lost>;

/// A program that Xdebug has connected.
struct Link {
    id: u32,
    socket: Option<TcpStream>,
    /// What it said while another one had the attention.
    packets: VecDeque<Element>,
    /// Where its files are, when that is not where the project is.
    map: Option<PathMap>,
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

impl Link {
    fn new(id: u32, socket: Option<TcpStream>) -> Self {
        Self {
            id,
            socket,
            packets: VecDeque::new(),
            map: None,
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
        }
    }
}

impl Drop for Link {
    /// The program goes on without a debugger.
    fn drop(&mut self) {
        // The thread that reads has the socket too.
        if let Some(socket) = &self.socket {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

struct Bridge {
    root: PathBuf,
    events: Receiver<Event>,
    /// For the threads that wait for something.
    sender: Sender<Event>,
    /// What came while an answer was awaited.
    later: VecDeque<Event>,
    messages: Sender<Value>,
    child: Option<Child>,
    /// The output of the program has not ended.
    writes: bool,
    /// Gone with the session, so that nobody waits for Xdebug any more.
    alive: Arc<()>,
    /// The program has ended, or the editor does not want to know more.
    ended: bool,
    /// It waits for one program after another, and did not start them.
    listens: bool,
    /// Its place among the sessions that share the port, and that port.
    window: Option<Window>,
    port: u16,
    /// The key of the project, which a program can have in its request.
    key: String,
    /// Programs that nobody has said anything about yet.
    offers: Vec<(Instant, Value)>,
    remote: Remote,
    /// The program that the editor sees.
    link: Link,
    /// Others that run, or wait for the first command.
    parked: Vec<Link>,
    links: u32,
    /// All breakpoints of lines and names of exceptions, for the programs to come.
    files: HashMap<PathBuf, Vec<Value>>,
    names: Vec<String>,
}

/// Speaks to the editor until it goes away, or until the program has ended.
///
/// # Errors
/// Returns an error if a message cannot be written.
pub fn run(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
) -> io::Result<()> {
    let (sender, events) = mpsc::channel();
    let (messages, answers) = mpsc::channel();
    let editor = sender.clone();
    thread::spawn(move || {
        let mut input = BufReader::new(input);
        while let Ok(Some(request)) = adapter::read(&mut input) {
            if editor.send(Event::Request(request)).is_err() {
                return;
            }
        }
        let _ = editor.send(Event::Gone);
    });
    let writer = thread::spawn(move || tell(output, &answers));
    let mut bridge = Bridge::new(events, sender, messages);
    bridge.work();
    bridge.close();
    // The last messages are written once nobody can send more.
    drop(bridge);
    writer.join().unwrap_or(Ok(()))
}

fn tell(mut output: impl Write, answers: &Receiver<Value>) -> io::Result<()> {
    while let Ok(message) = answers.recv() {
        adapter::write(&mut output, &message)?;
    }
    Ok(())
}

impl Bridge {
    fn new(events: Receiver<Event>, sender: Sender<Event>, messages: Sender<Value>) -> Self {
        Self {
            root: PathBuf::new(),
            events,
            sender,
            later: VecDeque::new(),
            messages,
            child: None,
            writes: false,
            alive: Arc::new(()),
            ended: false,
            listens: false,
            window: None,
            port: PORT,
            key: String::new(),
            offers: Vec::new(),
            remote: Remote::default(),
            link: Link::new(0, None),
            parked: Vec::new(),
            links: 0,
            files: HashMap::new(),
            names: Vec::new(),
        }
    }

    fn work(&mut self) {
        while !self.ended {
            let event = match self.later.pop_front() {
                Some(event) => Ok(event),
                None => self.events.recv_timeout(TICK),
            };
            let lost = match event {
                Ok(event) => self.handle(event).is_err(),
                Err(RecvTimeoutError::Timeout) => {
                    self.look_after();
                    false
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if lost {
                if !self.listens {
                    return;
                }
                self.leave();
            }
            self.turn();
        }
    }

    fn handle(&mut self, event: Event) -> Result<(), Lost> {
        match event {
            Event::Request(request) => return self.request(&request),
            Event::Gone => self.ended = true,
            Event::Connected(socket) => self.connected(socket),
            Event::Exchange(message) => self.hear(&message),
            Event::Alone => self.join_again(),
            Event::Packet(id, packet) if id == self.link.id => return self.packet(&packet),
            Event::Packet(id, packet) => {
                if let Some(link) = self.parked.iter_mut().find(|link| link.id == id) {
                    link.packets.push_back(packet);
                }
            }
            Event::Closed(id) if id == self.link.id => {
                self.leave();
                if self.child.is_none() && !self.listens {
                    self.event("terminated", &json!({}));
                    self.ended = true;
                }
            }
            Event::Closed(id) => self.parked.retain(|link| link.id != id),
            Event::Output(text) => {
                self.event("output", &json!({"category": "stdout", "output": text}));
            }
            Event::OutputEnded => self.writes = false,
        }
        Ok(())
    }

    /// Forgets the program that the editor sees.
    fn leave(&mut self) {
        let stopped = self.link.phase == Phase::Stopped;
        self.link = Link::new(0, None);
        if stopped && self.listens {
            self.event("continued", &json!({"threadId": 1}));
        }
    }

    /// Unless the program is stopped, one that has something to say gets the attention. So a page
    /// can ask another page of the same site, and both can stop.
    fn turn(&mut self) {
        if self.link.phase == Phase::Stopped {
            return;
        }
        let waits = |link: &Link| !link.packets.is_empty();
        let Some(next) = self.parked.iter().position(waits) else {
            return;
        };
        let next = self.parked.remove(next);
        let last = std::mem::replace(&mut self.link, next);
        if last.socket.is_some() {
            self.parked.push(last);
        }
        let id = self.link.id;
        let packets = std::mem::take(&mut self.link.packets);
        let packets = packets.into_iter().map(|packet| Event::Packet(id, packet));
        self.later.extend(packets);
    }

    // To the editor.

    fn say(&self, message: Value) {
        let _ = self.messages.send(message);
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
                rust_i18n::set_locale(arguments["locale"].as_str().unwrap_or("en"));
                let filters = ["all", "uncaught", "errors"].map(|it| json!({"filter": it}));
                let body = json!({
                    "supportsSetVariable": true,
                    "supportsExceptionFilterOptions": true,
                    "exceptionBreakpointFilters": filters,
                    // Neruvik knows these two, and the protocol does not.
                    "supportsPauseRequest": false,
                    "supportsPathsRequest": true,
                });
                self.answer(request, &body);
            }
            "launch" => match self.launch(arguments) {
                Ok(()) => self.answer(request, &json!({})),
                Err(reason) => {
                    self.refuse(request, &reason);
                    self.ended = true;
                }
            },
            // The programs come by themselves, so the breakpoints are wanted now.
            "attach" => match self.listen(arguments) {
                Ok(()) => {
                    self.answer(request, &json!({}));
                    self.event("initialized", &json!({}));
                }
                Err(reason) => {
                    self.refuse(request, &reason);
                    self.ended = true;
                }
            },
            "paths" => {
                self.remote.learn(&self.root, &arguments["targets"]);
                self.answer(request, &json!({}));
                self.bid();
            }
            "setBreakpoints" => {
                let file = PathBuf::from(arguments["source"]["path"].as_str().unwrap_or_default());
                let lines = arguments["breakpoints"].as_array().cloned();
                let lines = lines.unwrap_or_default();
                for link in self.parked.iter_mut().chain([&mut self.link]) {
                    link.waiting.insert(file.clone(), lines.clone());
                }
                self.files.insert(file, lines);
                if self.link.phase == Phase::Stopped {
                    self.set_breakpoints()?;
                }
                self.answer(request, &json!({}));
            }
            "setExceptionBreakpoints" => {
                self.names = exception_names(arguments);
                for link in self.parked.iter_mut().chain([&mut self.link]) {
                    link.wanted = Some(self.names.clone());
                }
                if self.link.phase == Phase::Stopped {
                    self.set_breakpoints()?;
                }
                self.answer(request, &json!({}));
            }
            "configurationDone" => {
                self.answer(request, &json!({}));
                if !self.listens {
                    self.go_on("run")?;
                }
            }
            "continue" => self.step(request, "run")?,
            "next" => self.step(request, "step_over")?,
            "stepIn" => self.step(request, "step_into")?,
            "stepOut" => self.step(request, "step_out")?,
            "stackTrace" => self.when_stopped(request, Self::stack)?,
            "scopes" => self.when_stopped(request, Self::scopes)?,
            "variables" => self.when_stopped(request, Self::variables)?,
            "setVariable" => self.when_stopped(request, Self::set_variable)?,
            "evaluate" => self.when_stopped(request, Self::evaluated)?,
            "disconnect" => {
                self.answer(request, &json!({}));
                self.ended = true;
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
        if self.link.phase != Phase::Stopped {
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
        self.root = directory(arguments);
        let failed = |error| t!("debugger.error.php", error = error).into_owned();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        // One pipe keeps the order of errors and the rest.
        let (output, writer) = std::io::pipe().map_err(failed)?;
        let both = writer.try_clone().map_err(failed)?;
        let mut command = std::process::Command::new("php");
        command.current_dir(&self.root);
        if arguments["loadXdebug"] == true {
            command.args(LOAD);
        }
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
        // One connection. A copy of the process would wait for ever for an answer to the next
        // one, and without a listener it goes on.
        self.accept(listener);
        Ok(())
    }

    /// Waits for programs that somebody else starts.
    fn listen(&mut self, arguments: &Value) -> Result<(), String> {
        let port = arguments["port"]
            .as_u64()
            .and_then(|port| port.try_into().ok());
        let port = port.unwrap_or(PORT);
        self.root = directory(arguments);
        self.key = arguments["key"].as_str().unwrap_or_default().to_owned();
        self.port = port;
        self.window = Some(Window::join(port, &self.name(), &self.sender)?);
        self.listens = true;
        Ok(())
    }

    /// The name of the project, for the other windows.
    fn name(&self) -> String {
        last_name(&self.root.to_string_lossy()).to_owned()
    }

    /// The process with the port is gone, and somebody has to take its place.
    fn join_again(&mut self) {
        self.offers.clear();
        match Window::join(self.port, &self.name(), &self.sender) {
            Ok(window) => self.window = Some(window),
            Err(reason) => {
                let text = json!({"category": "console", "output": format!("{reason}\n")});
                self.event("output", &text);
                self.event("terminated", &json!({}));
                self.ended = true;
            }
        }
    }

    /// What the process with the port says.
    fn hear(&mut self, message: &Value) {
        if message["offer"].is_u64() {
            self.offers.push((Instant::now(), message.clone()));
            self.bid();
        } else if let Some(program) = message["program"].as_u64() {
            let socket = self.window.as_ref().and_then(|it| it.take(program));
            if let Some(socket) = socket {
                self.connected(socket);
            }
        } else if message["windows"].is_array() {
            self.event("sharing", &json!({"windows": message["windows"]}));
        } else if message["stranger"].is_string() {
            self.event("stranger", &json!({"path": message["stranger"]}));
        }
    }

    /// Says which programs are of this project. Those from another place wait for the paths of the
    /// run targets.
    fn bid(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let offers = std::mem::take(&mut self.offers);
        for (since, offer) in offers {
            let uri = offer["uri"].as_str().unwrap_or_default();
            let path = remote_path(uri).unwrap_or_else(|| uri.to_owned());
            let key = !self.key.is_empty() && offer["key"] == *self.key;
            let waits = !key && !self.remote.is_known() && since.elapsed() < PATHS;
            if waits && !places::is_here(&self.root, &path) {
                self.offers.push((since, offer));
                continue;
            }
            let (claim, length, proof) = self.remote.claim(&self.root, &path);
            window.bid(&Bid {
                offer: offer["offer"].as_u64().unwrap_or_default(),
                key,
                claim,
                length,
                // Only a guess needs one.
                proof: proof.filter(|_| claim == Claim::Guess),
            });
        }
    }

    /// Waits for the one connection of the program that was started.
    fn accept(&mut self, listener: TcpListener) {
        let sender = self.sender.clone();
        let alive = Arc::downgrade(&self.alive);
        thread::spawn(move || {
            while alive.strong_count() > 0 {
                match listener.accept() {
                    Ok((socket, _)) => {
                        let _ = sender.send(Event::Connected(socket));
                        return;
                    }
                    // Nobody is there, or somebody went away at once.
                    Err(_) => thread::sleep(TICK / 5),
                }
            }
        });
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
        self.links += 1;
        let id = self.links;
        self.parked.push(Link::new(id, Some(socket)));
        let sender = self.sender.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(reading);
            while let Ok(Some(packet)) = dbgp::read(&mut reader) {
                if sender.send(Event::Packet(id, packet)).is_err() {
                    return;
                }
            }
            let _ = sender.send(Event::Closed(id));
        });
    }

    /// Ends the session when the program has ended.
    fn look_after(&mut self) {
        self.bid();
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
                Ok(Event::Gone) => {
                    self.ended = true;
                    break;
                }
                _ => {}
            }
        }
        // A signal leaves no code.
        match status.code() {
            Some(code) => self.event("exited", &json!({"exitCode": code})),
            None => self.event("terminated", &json!({})),
        }
        self.ended = true;
    }

    fn close(&mut self) {
        self.leave();
        self.parked.clear();
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    // Xdebug.

    fn send(&mut self, command: &Command) -> Result<u32, Lost> {
        self.link.number += 1;
        let socket = self.link.socket.as_mut().ok_or(Lost)?;
        let sent = socket.write_all(&command.bytes(self.link.number));
        sent.map_err(|_| Lost)?;
        Ok(self.link.number)
    }

    /// Asks Xdebug while the program is stopped. What else comes until the answer waits.
    fn ask(&mut self, command: &Command) -> Result<Element, Lost> {
        let number = self.send(command)?.to_string();
        let end = Instant::now() + PATIENCE;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left).map_err(|_| Lost)? {
                Event::Packet(id, packet)
                    if id == self.link.id && packet.attribute("transaction_id") == number =>
                {
                    return Ok(packet);
                }
                Event::Gone => {
                    self.ended = true;
                    return Err(Lost);
                }
                Event::Closed(id) if id == self.link.id => return Err(Lost),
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
            self.link.phase = Phase::Stopped;
            if self.listens {
                return self.welcome(packet.attribute("fileuri"));
            }
            self.event("initialized", &json!({}));
            return Ok(());
        }
        match packet.attribute("status") {
            "break" if self.link.phase == Phase::Running => {
                self.link.phase = Phase::Stopped;
                return self.stopped(packet);
            }
            // The script is done. It ends once it may go on.
            "stopping" if self.link.phase == Phase::Running => {
                self.send(&Command::new("run"))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn step(&mut self, request: &Value, command: &'static str) -> Result<(), Lost> {
        if self.link.phase != Phase::Stopped {
            self.refuse(request, &t!("debugger.unsupported"));
            return Ok(());
        }
        self.answer(request, &json!({}));
        self.go_on(command)
    }

    fn go_on(&mut self, command: &'static str) -> Result<(), Lost> {
        self.link.references.clear();
        self.link.spots.clear();
        self.link.fatal = None;
        self.link.going = command;
        self.link.phase = Phase::Running;
        self.send(&Command::new(command)).map(|_| ())
    }

    /// Replaces the breakpoints of the files that have changed.
    fn set_breakpoints(&mut self) -> Result<(), Lost> {
        for (file, lines) in std::mem::take(&mut self.link.waiting) {
            for id in self.link.breakpoints.remove(&file).unwrap_or_default() {
                self.link.logs.remove(&id);
                self.ask(&Command::new("breakpoint_remove").with('d', id))?;
            }
            let Some(uri) = self.uri(&file) else {
                continue;
            };
            let mut ids = Vec::new();
            for one in &lines {
                let id = self.set_breakpoint(&uri, one)?;
                if let Some(log) = one["logMessage"].as_str() {
                    self.link.logs.insert(id.clone(), log.to_owned());
                }
                ids.push(id);
            }
            self.link.breakpoints.insert(file, ids);
        }
        if let Some(names) = self.link.wanted.take() {
            for id in std::mem::take(&mut self.link.exceptions) {
                self.ask(&Command::new("breakpoint_remove").with('d', id))?;
            }
            for name in names {
                let command = Command::new("breakpoint_set").with('t', "exception");
                let answer = self.ask(&command.with('x', name))?;
                self.link.exceptions.push(answer.attribute("id").to_owned());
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
                    place = format!("{}:{line}", last_name(uri.path())),
                    condition = condition,
                    reason = reason
                );
                self.event(
                    "output",
                    &json!({"category": "console", "output": format!("{text}\n")}),
                );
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
        let log = breakpoint.and_then(|it| self.link.logs.get(it.attribute("id")));
        if let Some(log) = log.cloned() {
            let text = self.printed(&log)?;
            self.event(
                "output",
                &json!({"category": "console", "output": format!("{text}\n")}),
            );
            // A step that comes to the line ends there.
            if self.link.going == "run" {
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
            self.add_source(&mut frame, message.attribute("filename"));
            self.link.fatal = (exception == FATAL).then_some(frame);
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
                self.add_source(&mut row, frame.attribute("filename"));
                row
            })
            .collect();
        self.link.frames = frames.len();
        // The functions are gone by then, and only the error knows its line.
        if let Some(fatal) = self.link.fatal.clone() {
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
            let main = self.link.frames.saturating_sub(1);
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
        self.link.references.push(reference);
        self.link.references.len()
    }

    fn variables(&mut self, arguments: &Value) -> Answer {
        let number = index(&arguments["variablesReference"]);
        let Some(reference) = self.link.references.get(number).cloned() else {
            return Ok(Ok(json!({"variables": []})));
        };
        let (depth, context) = match &reference {
            Reference::Known(values) => {
                let rows: Vec<Value> = values.iter().map(|value| self.known(value)).collect();
                return Ok(Ok(json!({"variables": rows})));
            }
            Reference::Context { depth, context } | Reference::Property { depth, context, .. } => {
                (*depth, context.clone())
            }
        };
        let command = match &reference {
            Reference::Context { .. } => Command::new("context_get"),
            Reference::Property { name, page, .. } => {
                Command::new("property_get").with('n', name).with('p', page)
            }
            Reference::Known(_) => return Ok(Ok(json!({"variables": []}))),
        };
        let answer = self.ask(&command.with('d', depth).with('c', &context))?;
        if let Some(error) = answer.error() {
            return Ok(Err(error));
        }
        let parent = match &reference {
            Reference::Context { .. } => &answer,
            Reference::Property { .. } | Reference::Known(_) => {
                answer.child("property").unwrap_or(&answer)
            }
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
            self.link
                .spots
                .insert((number, property.part("name")), spot);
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
            let mut row = json!({"name": property.part("name"), "value": value, "type": kind,
                "variablesReference": reference, "code": code(property)});
            let name = property.part("fullname");
            if name.starts_with('$') {
                row["evaluateName"] = json!(name);
            }
            rows.push(row);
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
        let Some(spot) = self.link.spots.get(&(number, name.clone())).cloned() else {
            return constant();
        };
        if !spot.name.starts_with('$') || spot.name == "$this" {
            return constant();
        }
        let global = spot.context == "0" && spot.depth > 0 && spot.depth + 1 == self.link.frames;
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

impl Bridge {
    /// The value of an expression that the person wrote.
    fn evaluated(&mut self, arguments: &Value) -> Answer {
        let depth = index(&arguments["frameId"]);
        let expression = arguments["expression"].as_str().unwrap_or_default();
        let expression = expression.trim().trim_end_matches(';').trim_end();
        // What is a place in memory can be opened as far as it goes, and changed.
        if is_path(expression) {
            let command = Command::new("property_get").with('d', depth);
            let answer = self.ask(&command.with('c', 0).with('n', expression))?;
            if let Some(property) = answer.child("property") {
                let (value, kind) = shown(property);
                let reference = if property.attribute("children") == "1" {
                    self.refer(Reference::Property {
                        depth,
                        context: "0".into(),
                        name: expression.into(),
                        object: property.attribute("type") == "object",
                        page: 0,
                    })
                } else {
                    0
                };
                return Ok(Ok(
                    json!({"result": value, "type": kind, "variablesReference": reference}),
                ));
            }
        }
        if depth > 0 {
            return Ok(Err(t!("debugger.php.only_last").into_owned()));
        }
        let levels = |count: usize| {
            Command::new("feature_set")
                .with('n', "max_depth")
                .with('v', count)
        };
        self.ask(&levels(DEEP))?;
        let value = self.evaluate(expression)?;
        self.ask(&levels(1))?;
        Ok(value.map(|value| {
            let row = self.known(&value);
            json!({"result": row["value"], "type": row["type"],
                "variablesReference": row["variablesReference"]})
        }))
    }

    /// A row for a value that came with an expression.
    fn known(&mut self, property: &Element) -> Value {
        let (value, kind) = shown(property);
        let children: Vec<Element> = property.all("property").cloned().collect();
        let reference = if children.is_empty() {
            0
        } else {
            self.refer(Reference::Known(children))
        };
        json!({"name": property.part("name"), "value": value, "type": kind,
            "variablesReference": reference})
    }

    /// A program has connected by itself: it gets the breakpoints and goes on.
    fn welcome(&mut self, uri: &str) -> Result<(), Lost> {
        let path = remote_path(uri).unwrap_or_else(|| uri.to_owned());
        if !self.remote.is_known() && !places::is_here(&self.root, &path) {
            self.await_paths()?;
        }
        let place = self.remote.find(&self.root, &path);
        let file = match &place {
            Place::Here(file) => file.clone(),
            Place::There(map, file) => {
                self.link.map = Some(map.clone());
                file.clone()
            }
            Place::Unknown => path,
        };
        let text = if matches!(place, Place::Unknown) {
            t!("debugger.php.connected.unknown", file = file)
        } else {
            t!("debugger.php.connected", file = file)
        };
        self.event("process", &json!({"name": last_name(&file)}));
        self.event(
            "output",
            &json!({"category": "console", "output": format!("{text}\n")}),
        );
        self.link.waiting = self.files.clone();
        self.link.wanted = Some(self.names.clone());
        self.set_breakpoints()?;
        self.go_on("run")
    }

    /// The editor asks the run targets where their files are, which takes a moment.
    fn await_paths(&mut self) -> Result<(), Lost> {
        let end = Instant::now() + PATHS;
        while !self.remote.is_known() {
            let left = end.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(Event::Request(request)) if request["command"] == "paths" => {
                    self.request(&request)?;
                }
                Ok(Event::Gone) => {
                    self.ended = true;
                    return Err(Lost);
                }
                Ok(other) => self.later.push_back(other),
                Err(_) => return Ok(()),
            }
        }
        Ok(())
    }

    /// What Xdebug calls a file of the project.
    fn uri(&self, file: &Path) -> Option<url::Url> {
        // It knows a file by its real path.
        let real = dunce::canonicalize(file);
        if let Some(map) = &self.link.map {
            let there = map
                .to_target(file)
                .or_else(|| map.to_target(real.as_ref().ok()?))?;
            return remote_uri(&there);
        }
        url::Url::from_file_path(real.as_deref().unwrap_or(file)).ok()
    }

    /// Adds the file to a frame. Code from `eval` has none.
    fn add_source(&self, frame: &mut Value, uri: &str) {
        let Some(path) = remote_path(uri) else {
            return;
        };
        let inside = self.link.map.as_ref().map(|map| map.to_project(&path));
        let path = match inside {
            Some(Some(inside)) => self.root.join(inside),
            // A library that is only there.
            Some(None) => return,
            None => path.into(),
        };
        frame["source"] = json!({"path": path});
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

/// The value of a property as PHP writes it. Empty for one that is not simple or not whole.
fn code(property: &Element) -> String {
    let kind = property.attribute("type");
    if kind != "string" {
        let simple = matches!(kind, "int" | "float" | "bool" | "null");
        return if simple {
            shown(property).0
        } else {
            String::new()
        };
    }
    if property.number("size") > TEXT {
        return String::new();
    }
    let text = property
        .child("value")
        .map_or_else(|| property.text(), Element::text);
    // Nothing in single quotes stands for something else.
    let text = text.replace('\\', "\\\\").replace('\'', "\\'");
    format!("'{text}'")
}

/// How many of the bytes are whole letters. Wrong bytes count too.
fn whole_letters(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => bytes.len(),
    }
}

/// Where the project is.
fn directory(arguments: &Value) -> PathBuf {
    arguments["cwd"].as_str().unwrap_or_default().into()
}

fn plural(key: &str, count: usize) -> String {
    neruvik_locales::plural_in(&rust_i18n::locale(), key, count)
}

#[cfg(test)]
mod tests;
