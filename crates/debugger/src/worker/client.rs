//! An adapter process and the messages it sends, by its standard input and output or by a port.

use neruvik_debugger::Tool;
use neruvik_plugin_api::debuggers::PORT;
use rust_i18n::t;
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// An adapter that listens on a port does so soon.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long one may take to end.
const GRACE: Duration = Duration::from_millis(500);
/// What it writes meanwhile, to say why it did not.
const MOST: usize = 4_000;

/// The longest message.
const LONGEST: usize = 32 * 1024 * 1024;

/// One adapter.
pub(super) struct Client {
    /// Tests have none.
    child: Option<Child>,
    input: Sender<String>,
    seq: i64,
    /// It reads its standard input, and notices when that is closed.
    reads: bool,
}

/// A program of a tool, with nothing from this process in its environment.
fn command(program: &str, tool: &Tool) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .envs(&tool.variables)
        .current_dir(&tool.directory);
    // What the adapter starts is in its group, and ends with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    command
}

impl Client {
    /// Nobody reads what is sent.
    #[cfg(test)]
    pub(super) fn silent() -> Self {
        Self {
            child: None,
            input: mpsc::channel().0,
            seq: 0,
            reads: false,
        }
    }

    /// Starts the adapter. Its messages come from the receiver, which ends with it.
    pub(super) fn start(tool: &Tool) -> io::Result<(Self, Receiver<Value>)> {
        let (program, args) = tool
            .command
            .split_first()
            .ok_or_else(|| io::Error::other(t!("debugger.error.no_command")))?;
        if tool.command.iter().any(|argument| argument.contains(PORT)) {
            return Self::connect(tool);
        }
        let mut child = command(program, tool)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdin = stdin.ok_or_else(|| io::Error::other(t!("debugger.error.no_stdin")))?;
        let stdout = child.stdout.take();
        let stdout = stdout.ok_or_else(|| io::Error::other(t!("debugger.error.no_stdout")))?;
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || listen(stdout, &sender));
        let (input, writes) = mpsc::channel();
        thread::spawn(move || tell(stdin, &writes));
        let client = Self {
            child: Some(child),
            input,
            seq: 0,
            reads: true,
        };
        Ok((client, messages))
    }

    /// Starts an adapter that listens on a port. What is sent waits until it does.
    fn connect(tool: &Tool) -> io::Result<(Self, Receiver<Value>)> {
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = free.local_addr()?.port();
        drop(free);
        let arguments = tool.command.iter();
        let mut arguments = arguments.map(|argument| argument.replace(PORT, &port.to_string()));
        let (output, writer) = io::pipe()?;
        let mut process = command(&arguments.next().unwrap_or_default(), tool);
        process
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer);
        let child = process.spawn()?;
        // Its ends of the pipe would keep the output open.
        drop(process);
        let (sender, messages) = mpsc::channel();
        let (input, writes) = mpsc::channel();
        thread::spawn(move || {
            let words = Words::of(output, port, sender.clone());
            if let Some((reader, writer)) = words.socket(port) {
                thread::spawn(move || tell(writer, &writes));
                return listen(reader, &sender);
            }
            let output = words.before.lock().map(|text| text.trim().to_owned());
            let output = output.unwrap_or_default();
            let reason = t!("debugger.error.no_connection", port = port, output = output);
            // It is the answer to the first request.
            let _ = sender.send(json!({"type": "response", "request_seq": 1,
                "success": false, "message": reason, "body": {"whole": true}}));
        });
        let client = Self {
            child: Some(child),
            input,
            seq: 0,
            reads: false,
        };
        Ok((client, messages))
    }

    /// The process of the adapter.
    pub(super) fn process(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub(super) fn request(&mut self, command: &str, arguments: &Value) -> i64 {
        self.seq += 1;
        let message =
            json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments});
        let _ = self.input.send(message.to_string());
        self.seq
    }

    /// Refuse a request from the adapter, such as `runInTerminal`.
    pub(super) fn refuse(&mut self, request: &Value) {
        self.seq += 1;
        let message = json!({"seq": self.seq, "type": "response", "request_seq": request["seq"],
            "command": request["command"], "success": false, "message": t!("debugger.unsupported")});
        let _ = self.input.send(message.to_string());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let Some(child) = &mut self.child else {
            return;
        };
        // Without an input the adapter ends, and ends the program before that.
        self.input = mpsc::channel().0;
        let end = Instant::now() + GRACE;
        while self.reads && Instant::now() < end {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        // What the adapter left behind.
        #[cfg(unix)]
        if let Ok(group) = libc::pid_t::try_from(child.id()) {
            // SAFETY: killpg takes plain integers and touches no memory of this process.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Passes the messages of the adapter on.
fn listen(reader: impl Read, sender: &Sender<Value>) {
    let mut reader = BufReader::new(reader);
    while let Ok(message) = read(&mut reader) {
        if sender.send(message).is_err() {
            break;
        }
    }
}

/// One message. Adapters may write more headers than the length.
fn read(reader: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((header, value)) = line.split_once(':')
            && header.eq_ignore_ascii_case("Content-Length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let size = length.filter(|length| *length <= LONGEST);
    let mut body = vec![0; size.ok_or(io::ErrorKind::InvalidData)?];
    reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

/// Writes what is to be sent.
fn tell(mut writer: impl Write, writes: &Receiver<String>) {
    while let Ok(body) = writes.recv() {
        let sent = write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len());
        if sent.and_then(|()| writer.flush()).is_err() {
            break;
        }
    }
}

/// What an adapter with a port writes to its output, where the program can write too.
struct Words {
    /// What came before the connection.
    before: Arc<Mutex<String>>,
    connected: Arc<AtomicBool>,
    /// The adapter has ended.
    over: Arc<AtomicBool>,
}

impl Words {
    fn of(output: impl Read + Send + 'static, port: u16, to: Sender<Value>) -> Self {
        let words = Self {
            before: Arc::default(),
            connected: Arc::default(),
            over: Arc::default(),
        };
        let (before, connected) = (Arc::clone(&words.before), Arc::clone(&words.connected));
        let over = Arc::clone(&words.over);
        let port = format!(":{port}");
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            let mut line = Vec::new();
            while let Ok(1..) = io::BufRead::read_until(&mut reader, b'\n', &mut line) {
                let text = String::from_utf8_lossy(&line).into_owned();
                line.clear();
                if !connected.load(Ordering::Relaxed) {
                    if let Ok(mut before) = before.lock()
                        && before.len() < MOST
                    {
                        before.push_str(&text);
                    }
                } else if !text.contains(&port) {
                    // The other lines say where it listens.
                    let body = json!({"category": "stdout", "output": text});
                    let _ = to.send(json!({"type": "event", "event": "output", "body": body}));
                }
            }
            over.store(true, Ordering::Relaxed);
        });
        words
    }

    /// Connects as soon as the adapter listens.
    fn socket(&self, port: u16) -> Option<(TcpStream, TcpStream)> {
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end && !self.over.load(Ordering::Relaxed) {
            if let Ok(socket) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
                self.connected.store(true, Ordering::Relaxed);
                let _ = socket.set_nodelay(true);
                return Some((socket.try_clone().ok()?, socket));
            }
            thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_that_ends_at_once_says_why() {
        let tool = Tool {
            command: vec!["cargo".into(), format!("no-command-{PORT}")],
            variables: std::env::vars().collect(),
            directory: std::env::temp_dir(),
        };
        let (_client, messages) = Client::start(&tool).expect("cargo starts");
        let answer = messages.recv_timeout(Duration::from_secs(20));
        let answer = answer.expect("an answer");
        assert_eq!(answer["success"], false);
        let message = answer["message"].as_str().unwrap_or_default();
        assert!(message.contains("no-command-"), "{message}");
    }
}
