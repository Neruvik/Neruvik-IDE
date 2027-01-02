//! One port for all windows of Neruvik.
//!
//! Xdebug connects to one port, and each window has a session of its own. So the port belongs to a
//! process of its own, which the first session starts: it asks the sessions whose program has
//! connected, and passes the connection on. It ends with the last session. A program that is
//! nobody's goes on without a debugger.
//!
//! Sessions reach it by another port of this computer. A file that only this user can read has
//! its number and a secret.

use crate::adapter::{Command, Element, is_near, packet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// What the process says once it has the port, and when another program has it.
pub(crate) const READY: &str = "ready";
pub(crate) const TAKEN: &str = "taken";

const TICK: Duration = Duration::from_millis(20);
/// Somebody that connects says soon who it is.
const PATIENCE: Duration = Duration::from_secs(5);
/// A session may have to ask the run targets where their files are.
const BIDS: Duration = Duration::from_secs(12);
/// The longest line of a session, which can have a file in it.
const LONGEST: u64 = 4 * 1024 * 1024;

/// How to reach the process that has a port.
#[derive(Deserialize, Serialize)]
pub(crate) struct Card {
    pub control: u16,
    pub secret: String,
}

impl Card {
    fn path(port: u16) -> PathBuf {
        if cfg!(test) {
            return std::env::temp_dir().join(format!("neruvik-test-{port}.json"));
        }
        let own = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let directory = own("XDG_RUNTIME_DIR")
            .or_else(|| own("LOCALAPPDATA"))
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(own("HOME")?).join(".cache")));
        let directory = directory.unwrap_or_else(std::env::temp_dir);
        directory
            .join("neruvik")
            .join(format!("xdebug-{port}.json"))
    }

    pub(crate) fn read(port: u16) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(Self::path(port)).ok()?).ok()
    }

    fn write(&self, port: u16) -> io::Result<()> {
        let path = Self::path(port);
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let draft = path.with_extension(format!("{}.new", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let _ = std::fs::remove_file(&draft);
        options
            .open(&draft)?
            .write_all(&serde_json::to_vec(self)?)?;
        std::fs::rename(draft, path)
    }

    /// Takes the file away, unless it is from another process already.
    fn remove(&self, port: u16) {
        if Self::read(port).is_some_and(|there| there.secret == self.secret) {
            let _ = std::fs::remove_file(Self::path(port));
        }
    }
}

/// How sure a session is that a program is of its project.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Claim {
    #[default]
    None,
    /// A file of the project has a path with the same end. Other projects have such files too.
    Guess,
    /// A run target has the file at this path.
    Target,
    /// The file is in the directory of the project.
    Here,
}

/// What a session says about a program.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Bid {
    pub offer: u64,
    /// The program has the key of its project.
    pub key: bool,
    pub claim: Claim,
    /// How much of the path fits.
    pub length: usize,
    /// For a guess: a file there, and what is in that of the project.
    pub proof: Option<(String, String)>,
}

/// A session of a window.
struct Window {
    id: u64,
    name: String,
    socket: TcpStream,
}

#[derive(Default)]
struct State {
    windows: Vec<Window>,
    /// Somebody was here, so it is over when nobody is.
    used: bool,
    last: u64,
    /// Who waits for bids for a program.
    offers: HashMap<u64, Sender<(u64, Bid)>>,
    /// Who waits for the connection of the session to a program.
    programs: HashMap<u64, Sender<TcpStream>>,
}

/// The process that has the port.
pub(crate) struct Exchange {
    port: u16,
    card: Card,
    programs: TcpListener,
    sessions: TcpListener,
}

#[derive(Clone, Default)]
struct Desk(Arc<Mutex<State>>);

impl Exchange {
    /// Takes the port.
    pub(crate) fn open(port: u16) -> io::Result<Self> {
        // A container reaches this computer by another address than its own programs do.
        let programs = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        let sessions = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        programs.set_nonblocking(true)?;
        sessions.set_nonblocking(true)?;
        let mut secret = [0; 16];
        getrandom::fill(&mut secret).map_err(|error| io::Error::other(error.to_string()))?;
        let card = Card {
            control: sessions.local_addr()?.port(),
            secret: format!("{:032x}", u128::from_le_bytes(secret)),
        };
        card.write(port)?;
        Ok(Self {
            port,
            card,
            programs,
            sessions,
        })
    }

    /// Serves until the last session is gone.
    pub(crate) fn serve(self) {
        let desk = Desk::default();
        let start = Instant::now();
        loop {
            {
                let state = desk.state();
                if state.windows.is_empty() && (state.used || start.elapsed() > PATIENCE) {
                    break;
                }
            }
            let mut idle = true;
            if let Ok((socket, from)) = self.programs.accept()
                && is_near(from.ip())
            {
                idle = false;
                let desk = desk.clone();
                thread::spawn(move || desk.route(socket));
            }
            if let Ok((socket, _)) = self.sessions.accept() {
                idle = false;
                let (desk, secret) = (desk.clone(), self.card.secret.clone());
                thread::spawn(move || desk.greet(socket, &secret));
            }
            if idle {
                thread::sleep(TICK);
            }
        }
        self.card.remove(self.port);
    }
}

/// Writes one message to a session, or to the exchange.
pub(crate) fn tell(mut socket: &TcpStream, message: &Value) -> io::Result<()> {
    socket.write_all(format!("{message}\n").as_bytes())
}

/// The next message. None at the end.
pub(crate) fn hear(reader: &mut impl BufRead) -> Option<Value> {
    let mut line = Vec::new();
    reader.take(LONGEST).read_until(b'\n', &mut line).ok()?;
    serde_json::from_slice(&line).ok()
}

/// Sockets of a listener that does not block can do the same.
fn blocking(socket: &TcpStream, patience: Option<Duration>) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(patience)
}

impl Desk {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Somebody of this computer: a session, or its connection for a program.
    fn greet(&self, socket: TcpStream, secret: &str) {
        if blocking(&socket, Some(PATIENCE)).is_err() {
            return;
        }
        let Ok(reading) = socket.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(reading);
        let Some(hello) = hear(&mut reader).filter(|hello| hello["secret"] == secret) else {
            return;
        };
        if let Some(program) = hello["program"].as_u64() {
            let waits = self.state().programs.remove(&program);
            if let Some(waits) = waits {
                let _ = waits.send(socket);
            }
            return;
        }
        let _ = socket.set_read_timeout(None);
        let id = self.enter(hello["name"].as_str().unwrap_or_default(), &socket);
        while let Some(message) = hear(&mut reader) {
            let Ok(bid) = serde_json::from_value::<Bid>(message) else {
                continue;
            };
            if let Some(offer) = self.state().offers.get(&bid.offer) {
                let _ = offer.send((id, bid));
            }
        }
        self.leave(id);
    }

    fn enter(&self, name: &str, socket: &TcpStream) -> u64 {
        let mut state = self.state();
        state.last += 1;
        let id = state.last;
        if let Ok(socket) = socket.try_clone() {
            state.used = true;
            let name = name.to_owned();
            state.windows.push(Window { id, name, socket });
        }
        state.tell_windows();
        id
    }

    fn leave(&self, id: u64) {
        let mut state = self.state();
        state.windows.retain(|window| window.id != id);
        for offer in state.offers.values() {
            let _ = offer.send((id, Bid::default()));
        }
        state.tell_windows();
    }

    /// Finds the session of a program that has connected.
    fn route(&self, socket: TcpStream) {
        let Ok(mut program) = Program::read(socket) else {
            return;
        };
        let (bids, offer) = self.offer(&program);
        let mut bids = bids;
        // The best one first. Those that know the key need nothing else.
        bids.sort_by_key(|(_, bid)| std::cmp::Reverse((bid.key, bid.claim, bid.length)));
        for (window, bid) in bids {
            let sure = bid.key || bid.claim > Claim::Guess;
            let fits = sure || bid.claim == Claim::Guess && program.proves(bid.proof.as_ref());
            if fits && let Some(session) = self.call(window, offer) {
                program.join(&session);
                return;
            }
        }
        let stranger = json!({"stranger": program.path()});
        for window in &self.state().windows {
            let _ = tell(&window.socket, &stranger);
        }
    }

    /// Asks all sessions whether the program is theirs.
    fn offer(&self, program: &Program) -> (Vec<(u64, Bid)>, u64) {
        let (sender, answers) = mpsc::channel();
        let mut state = self.state();
        state.last += 1;
        let id = state.last;
        state.offers.insert(id, sender);
        let offer = json!({"offer": id, "uri": program.init.attribute("fileuri"),
            "key": program.init.attribute("idekey")});
        let mut asked: Vec<u64> = Vec::new();
        for window in &state.windows {
            if tell(&window.socket, &offer).is_ok() {
                asked.push(window.id);
            }
        }
        drop(state);
        let bids = collect(&answers, asked);
        self.state().offers.remove(&id);
        (bids, id)
    }

    /// The connection of a session for a program.
    fn call(&self, window: u64, program: u64) -> Option<TcpStream> {
        let (sender, session) = mpsc::channel();
        {
            let mut state = self.state();
            state.programs.insert(program, sender);
            let mut windows = state.windows.iter();
            let window = windows.find(|one| one.id == window)?;
            tell(&window.socket, &json!({"program": program})).ok()?;
        }
        let session = session.recv_timeout(PATIENCE).ok();
        self.state().programs.remove(&program);
        session
    }
}

impl State {
    /// Each window knows with whom it shares the port.
    fn tell_windows(&self) {
        let names: Vec<&str> = self.windows.iter().map(|one| &*one.name).collect();
        for window in &self.windows {
            let _ = tell(&window.socket, &json!({"windows": names}));
        }
    }
}

/// Waits for everybody who was asked, but not for ever.
fn collect(answers: &Receiver<(u64, Bid)>, mut asked: Vec<u64>) -> Vec<(u64, Bid)> {
    let end = Instant::now() + BIDS;
    let mut bids = Vec::new();
    while !asked.is_empty() {
        let left = end.saturating_duration_since(Instant::now());
        let Ok((window, bid)) = answers.recv_timeout(left) else {
            break;
        };
        asked.retain(|one| *one != window);
        let sure = bid.key && bid.claim > Claim::None;
        bids.push((window, bid));
        if sure {
            break;
        }
    }
    bids
}

/// A program that has connected and waits for its first command.
struct Program {
    socket: TcpStream,
    reader: BufReader<TcpStream>,
    init: Element,
    /// The same as it came, for the session.
    bytes: Vec<u8>,
}

impl Program {
    fn read(socket: TcpStream) -> io::Result<Self> {
        blocking(&socket, Some(PATIENCE))?;
        let mut reader = BufReader::new(socket.try_clone()?);
        let first = packet(&mut reader)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        let (init, body) = first;
        if init.name != "init" {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = format!("{}\0", body.len()).into_bytes();
        bytes.extend(body);
        bytes.push(0);
        Ok(Self {
            socket,
            reader,
            init,
            bytes,
        })
    }

    fn path(&self) -> String {
        let uri = self.init.attribute("fileuri");
        crate::adapter::remote_path(uri).unwrap_or_else(|| uri.to_owned())
    }

    /// Whether the program sees the same file as the project has.
    fn proves(&mut self, proof: Option<&(String, String)>) -> bool {
        let Some((path, text)) = proof else {
            return false;
        };
        let encoded = |text: &str| format!("base64_decode('{}')", crate::adapter::encoded(text));
        let (path, text) = (encoded(path), encoded(text));
        let same = format!("@file_get_contents({path}) === {text}");
        let command = Command::new("eval").data(&same);
        if (&self.socket).write_all(&command.bytes(1)).is_err() {
            return false;
        }
        let answer = packet(&mut self.reader).ok().flatten();
        let value = answer.and_then(|(answer, _)| Some(answer.child("property")?.text()));
        value.as_deref() == Some("1")
    }

    /// Passes everything on, both ways, until one of them is gone.
    fn join(mut self, session: &TcpStream) {
        let _ = self.socket.set_read_timeout(None);
        let _ = session.set_read_timeout(None);
        if (&*session).write_all(&self.bytes).is_err() {
            return;
        }
        thread::scope(|scope| {
            let socket = &self.socket;
            scope.spawn(move || {
                let _ = io::copy(&mut &*session, &mut &*socket);
                let _ = socket.shutdown(Shutdown::Both);
            });
            let _ = io::copy(&mut self.reader, &mut &*session);
            let _ = session.shutdown(Shutdown::Both);
        });
    }
}

/// Runs the process. The first line of the output is [`READY`], [`TAKEN`] or an error.
///
/// # Errors
/// Returns an error when nobody reads the output.
pub fn run(port: u16, mut output: impl Write) -> io::Result<()> {
    match Exchange::open(port) {
        Ok(exchange) => {
            writeln!(output, "{READY}")?;
            drop(output);
            exchange.serve();
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => writeln!(output, "{TAKEN}"),
        Err(error) => writeln!(output, "{error}"),
    }
}
