//! An adapter process and the messages it sends, by its standard input and output or by a port.

use crate::{Context, workspace};
use neruvik_plugin_api::debuggers::PORT;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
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

/// The program of an adapter.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Tool {
    /// Its name and its arguments.
    pub command: Vec<String>,
    pub variables: BTreeMap<String, String>,
    /// Without one it starts in the project.
    pub directory: Option<PathBuf>,
}

impl From<Vec<String>> for Tool {
    fn from(command: Vec<String>) -> Self {
        Self {
            command,
            ..Self::default()
        }
    }
}

impl Tool {
    fn directory<'a>(&'a self, root: &'a Path) -> &'a Path {
        self.directory.as_deref().unwrap_or(root)
    }
}

/// One adapter and the messages it sends.
pub(super) struct Client {
    /// Tests have none.
    pub(super) child: Option<Child>,
    pub(super) input: mpsc::SyncSender<String>,
    pub(super) messages: Receiver<Value>,
    pub(super) seq: i64,
    /// It reads its standard input, and notices when that is closed.
    pub(super) reads: bool,
}

impl Client {
    pub(super) fn start(root: &Path, tool: &Tool, ctx: &Context) -> io::Result<Self> {
        let (program, args) = tool
            .command
            .split_first()
            .ok_or_else(|| io::Error::other(t!("debugger.error.no_command")))?;
        if tool.command.iter().any(|argument| argument.contains(PORT)) {
            return Self::connect(root, tool, ctx);
        }
        let mut child = workspace::tool(program)
            .args(args)
            .envs(&tool.variables)
            .current_dir(tool.directory(root))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdin = stdin.ok_or_else(|| io::Error::other(t!("debugger.error.no_stdin")))?;
        let stdout = child.stdout.take();
        let stdout = stdout.ok_or_else(|| io::Error::other(t!("debugger.error.no_stdout")))?;
        let (sender, messages) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || listen(stdout, &sender, &ctx));
        let (input, writes) = mpsc::sync_channel(64);
        thread::spawn(move || tell(stdin, &writes));
        Ok(Self {
            child: Some(child),
            input,
            messages,
            seq: 0,
            reads: true,
        })
    }

    /// Starts an adapter that listens on a port. What is sent waits until it does.
    fn connect(root: &Path, tool: &Tool, ctx: &Context) -> io::Result<Self> {
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = free.local_addr()?.port();
        drop(free);
        let command = tool.command.iter();
        let mut command = command.map(|argument| argument.replace(PORT, &port.to_string()));
        let (output, writer) = io::pipe()?;
        let mut process = workspace::tool(&command.next().unwrap_or_default());
        process
            .args(command)
            .envs(&tool.variables)
            .current_dir(tool.directory(root))
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer);
        let child = process.spawn()?;
        // Its ends of the pipe would keep the output open.
        drop(process);
        let (sender, messages) = mpsc::channel();
        let (input, writes) = mpsc::sync_channel(64);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let words = Words::of(output, port, sender.clone(), &ctx);
            if let Some((reader, writer)) = words.socket(port) {
                thread::spawn(move || tell(writer, &writes));
                return listen(reader, &sender, &ctx);
            }
            let output = words.before.lock().map(|text| text.trim().to_owned());
            let output = output.unwrap_or_default();
            let reason = t!("debugger.error.no_connection", port = port, output = output);
            // It is the answer to the first request.
            let _ = sender.send(json!({"type": "response", "request_seq": 1,
                "success": false, "message": reason, "body": {"whole": true}}));
            ctx.request_repaint();
        });
        Ok(Self {
            child: Some(child),
            input,
            messages,
            seq: 0,
            reads: false,
        })
    }

    pub(super) fn request(&mut self, command: &str, arguments: &Value) -> i64 {
        self.seq += 1;
        let message =
            json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments});
        let _ = self.input.try_send(message.to_string());
        self.seq
    }

    /// Refuse a request from the adapter, such as `runInTerminal`.
    pub(super) fn refuse(&mut self, request: &Value) {
        self.seq += 1;
        let message = json!({"seq": self.seq, "type": "response", "request_seq": request["seq"],
            "command": request["command"], "success": false, "message": t!("debugger.unsupported")});
        let _ = self.input.try_send(message.to_string());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let Some(child) = &mut self.child else {
            return;
        };
        // Without an input the adapter ends, and ends the program before that.
        self.input = mpsc::sync_channel(0).0;
        let end = Instant::now() + GRACE;
        while self.reads && Instant::now() < end {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Passes the messages of the adapter on.
fn listen(reader: impl Read, sender: &Sender<Value>, ctx: &Context) {
    let mut reader = BufReader::new(reader);
    while let Ok(message) = crate::language::read_message(&mut reader) {
        if sender.send(message).is_err() {
            break;
        }
        ctx.request_repaint();
    }
    ctx.request_repaint();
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
    fn of(output: impl Read + Send + 'static, port: u16, to: Sender<Value>, ctx: &Context) -> Self {
        let words = Self {
            before: Arc::default(),
            connected: Arc::default(),
            over: Arc::default(),
        };
        let (before, connected) = (Arc::clone(&words.before), Arc::clone(&words.connected));
        let (over, ctx) = (Arc::clone(&words.over), ctx.clone());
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
                    ctx.request_repaint();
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
        let tool = Tool::from(vec!["cargo".to_owned(), format!("no-command-{PORT}")]);
        let root = std::env::temp_dir();
        let client = Client::start(&root, &tool, &Context::default()).expect("cargo starts");
        let answer = client.messages.recv_timeout(Duration::from_secs(20));
        let answer = answer.expect("an answer");
        assert_eq!(answer["success"], false);
        let message = answer["message"].as_str().unwrap_or_default();
        assert!(message.contains("no-command-"), "{message}");
    }
}
