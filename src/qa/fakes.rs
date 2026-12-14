//! Stand-ins for what a scenario cannot rely on: language servers, the agent's CLI and
//! HTTP services. Programs are copies of `qa/fakes/program.rs` that answer from a script;
//! HTTP requests go to a small server in this process.
use std::collections::BTreeMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use super::probe;
use super::scenario::Scenario;
use crate::workspace;

/// One run of the agent's CLI. The first run plays the first turn, and so on.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTurn {
    /// Text the prompt must contain.
    #[serde(default)]
    prompt_contains: Option<String>,
    /// A tool call to ask permission for first. Denied, the agent changes no files.
    #[serde(default)]
    asks: Option<ToolCall>,
    /// The files the agent writes.
    #[serde(default)]
    writes: BTreeMap<PathBuf, String>,
    /// The final answer: a text, or JSON for the modes that expect it.
    answer: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolCall {
    tool: String,
    input: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpReply {
    #[serde(default = "ok")]
    status: u16,
    #[serde(default)]
    body: Value,
    /// Answer with a server-sent event stream: these events, one after another. The reply's
    /// `body` is then not used.
    #[serde(default)]
    stream: Option<Vec<StreamEvent>>,
    /// With a `stream`: after the last event keep the connection open, sending a comment now
    /// and then, until the client hangs up or the run ends.
    #[serde(default)]
    stay_open: bool,
}

/// One event of a stream reply.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamEvent {
    #[serde(default)]
    event: Option<String>,
    data: String,
    #[serde(default)]
    id: Option<String>,
    /// How long to wait before sending it.
    #[serde(default)]
    delay_ms: u64,
}

impl StreamEvent {
    /// The event as the wire carries it.
    fn wire(&self) -> String {
        let mut text = String::new();
        if let Some(event) = &self.event {
            text.push_str(&format!("event: {event}\n"));
        }
        for line in self.data.lines() {
            text.push_str(&format!("data: {line}\n"));
        }
        if let Some(id) = &self.id {
            text.push_str(&format!("id: {id}\n"));
        }
        text.push('\n');
        text
    }
}

/// What the server answers to one path.
struct Prepared {
    status: u16,
    body: String,
    stream: Option<Vec<StreamEvent>>,
    stay_open: bool,
}

fn ok() -> u16 {
    200
}

/// The stand-ins of one run. They stop when this is dropped.
pub struct Fakes {
    _programs: tempfile::TempDir,
    _http: Option<HttpServer>,
}

impl Drop for Fakes {
    fn drop(&mut self) {
        crate::http::oauth::store::session_only(false);
        workspace::set_tools_dir(None);
    }
}

/// Start the scenario's stand-ins. The project's files come after them, because they may
/// name the address of the HTTP server as `${HTTP}`.
///
/// # Errors
///
/// Fails when a program cannot be compiled, a script cannot be written or a port opened.
pub fn start(file: &Path, scenario: &Scenario, root: &Path) -> Result<(Fakes, String), String> {
    let error = |e: io::Error| format!("fakes: {e}");
    let build = std::env::current_exe().map_err(error)?;
    // Beside the executable, so the compiled program can be hard-linked into place.
    let programs = tempfile::Builder::new()
        .prefix("qa-tools-")
        .tempdir_in(build.parent().unwrap_or(Path::new(".")))
        .map_err(error)?;
    if !scenario.agent.is_empty() {
        let script = install(file, programs.path(), "claude")?;
        write_agent(&script, &scenario.agent).map_err(error)?;
    }
    for (program, replies) in &scenario.language_servers {
        let script = install(file, programs.path(), program)?;
        write_language_server(&script, replies, root).map_err(error)?;
    }
    let http = if scenario.http.is_empty() {
        None
    } else {
        Some(HttpServer::start(&scenario.http).map_err(error)?)
    };
    let address = http
        .as_ref()
        .map_or_else(String::new, |server| format!("http://{}", server.address));
    // A run never writes a token to the person's credential store.
    crate::http::oauth::store::session_only(true);
    // Even without any: a run never starts the person's own agent.
    workspace::set_tools_dir(Some(programs.path().to_path_buf()));
    let fakes = Fakes {
        _programs: programs,
        _http: http,
    };
    Ok((fakes, address))
}

/// Put the program into `dir` under this name and return the folder for its script.
fn install(scenario_file: &Path, dir: &Path, name: &str) -> Result<PathBuf, String> {
    let program = compiled(scenario_file)?;
    let target = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    // A link, not a copy: Linux refuses to run a file that a process forked at the wrong
    // moment still holds open for writing.
    fs::hard_link(&program, &target)
        .or_else(|_| fs::copy(&program, &target).map(drop))
        .map_err(|e| format!("{}: {e}", target.display()))?;
    let script = dir.join(format!("{name}.d"));
    fs::create_dir(&script).map_err(|e| format!("{}: {e}", script.display()))?;
    Ok(script)
}

/// The compiled `qa/fakes/program.rs`, built once for each version of its source.
fn compiled(scenario_file: &Path) -> Result<PathBuf, String> {
    let source = scenario_file
        .ancestors()
        .skip(1)
        .map(|dir| dir.join("fakes").join("program.rs"))
        .find(|path| path.is_file())
        .ok_or_else(|| format!("no fakes/program.rs for {}", scenario_file.display()))?;
    let text = fs::read(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let build = std::env::current_exe().map_err(|e| e.to_string())?;
    let program = build.with_file_name(format!(
        "qa-fake-{:016x}{}",
        hasher.finish(),
        std::env::consts::EXE_SUFFIX
    ));
    if program.is_file() {
        return Ok(program);
    }
    // Under another name first, so a run beside this one never sees half a program.
    let partial = build.with_file_name(format!("qa-fake-{}.partial", std::process::id()));
    let output = Command::new("rustc")
        .args(["--edition", "2024", "--crate-name", "qa_fake", "-o"])
        .arg(&partial)
        .arg(&source)
        .output()
        .map_err(|e| format!("rustc, which builds the fakes: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    fs::rename(&partial, &program).map_err(|e| format!("{}: {e}", program.display()))?;
    Ok(program)
}

fn write_agent(script: &Path, turns: &[AgentTurn]) -> io::Result<()> {
    fs::write(script.join("agent"), "")?;
    for (index, turn) in turns.iter().enumerate() {
        let part = |name: &str| script.join(format!("{index}.{name}"));
        if let Some(text) = &turn.prompt_contains {
            fs::write(part("prompt"), text)?;
        }
        if let Some(call) = &turn.asks {
            let question = json!({
                "type": "control_request",
                "request_id": format!("qa-{index}"),
                "request": {
                    "subtype": "can_use_tool",
                    "tool_name": call.tool,
                    "input": call.input,
                },
            });
            fs::write(part("ask"), question.to_string())?;
        }
        for (path, text) in &turn.writes {
            write(&part("files").join(probe::native(path)), text)?;
        }
        let answer = match &turn.answer {
            Value::String(text) => text.clone(),
            value => value.to_string(),
        };
        let result = json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "session_id": "qa",
            "result": answer,
        });
        fs::write(part("answer"), result.to_string())?;
    }
    Ok(())
}

/// One file for each method. `${ROOT}` in a reply is the project's URI.
fn write_language_server(
    script: &Path,
    replies: &BTreeMap<String, Value>,
    root: &Path,
) -> io::Result<()> {
    let uri = crate::language::uri(root)?;
    let uri = uri.as_str().trim_end_matches('/');
    for (method, reply) in replies {
        fs::write(
            script.join(format!("{}.json", method.replace('/', "."))),
            reply.to_string().replace("${ROOT}", uri),
        )?;
    }
    Ok(())
}

fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)
}

/// Answers on a free local port until dropped.
struct HttpServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl HttpServer {
    /// `replies` is keyed by the method and the path, such as `GET /users`.
    fn start(replies: &BTreeMap<String, HttpReply>) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let replies: BTreeMap<String, Prepared> = replies
            .iter()
            .map(|(key, reply)| {
                let body = match &reply.body {
                    Value::Null => String::new(),
                    Value::String(text) => text.clone(),
                    value => value.to_string(),
                };
                let prepared = Prepared {
                    status: reply.status,
                    body,
                    stream: reply.stream.clone(),
                    stay_open: reply.stay_open,
                };
                (key.clone(), prepared)
            })
            .collect();
        let replies = Arc::new(replies);
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                // Each connection has a thread of its own: a stream that stays open must not
                // keep the other requests waiting.
                let (replies, stop) = (Arc::clone(&replies), Arc::clone(&stopped));
                std::thread::spawn(move || {
                    // A client that hangs up early is its own problem, not the server's.
                    let _ = stream.and_then(|stream| answer(stream, &replies, &stop));
                });
            }
        });
        Ok(Self {
            address,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread, which waits for a connection.
        let woken = TcpStream::connect(self.address).is_ok();
        if let Some(thread) = self.thread.take().filter(|_| woken) {
            let _ = thread.join();
        }
    }
}

fn answer(
    stream: TcpStream,
    replies: &BTreeMap<String, Prepared>,
    stop: &AtomicBool,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim_end().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().map_err(io::Error::other)?;
        }
    }
    io::copy(&mut reader.by_ref().take(length), &mut io::sink())?;
    let mut words = request.split_whitespace();
    let method = words.next().unwrap_or_default();
    let path = words.next().unwrap_or_default();
    let path = path.split('?').next().unwrap_or_default();
    let missing = Prepared {
        status: 404,
        body: format!("no reply for {method} {path}"),
        stream: None,
        stay_open: false,
    };
    let reply = replies.get(&format!("{method} {path}")).unwrap_or(&missing);
    if let Some(events) = &reply.stream {
        return stream_events(reader.into_inner(), events, reply.stay_open, stop);
    }
    let (status, body) = (reply.status, &reply.body);
    let kind = if serde_json::from_str::<Value>(body).is_ok() {
        "application/json"
    } else {
        "text/plain"
    };
    write!(
        reader.into_inner(),
        "HTTP/1.1 {status} QA\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Sends a server-sent event stream: the events in turn, then, when asked, comments until the
/// client hangs up or the run ends.
fn stream_events(
    mut stream: TcpStream,
    events: &[StreamEvent],
    stay_open: bool,
    stop: &AtomicBool,
) -> io::Result<()> {
    stream.write_all(
        b"HTTP/1.1 200 QA\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\
          Connection: close\r\n\r\n",
    )?;
    for event in events {
        std::thread::sleep(Duration::from_millis(event.delay_ms));
        stream.write_all(event.wire().as_bytes())?;
        stream.flush()?;
    }
    while stay_open && !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
        stream.write_all(b": keep-alive\n\n")?;
        stream.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_http_server_streams_events_while_other_requests_are_answered()
    -> Result<(), Box<dyn std::error::Error>> {
        let replies = serde_json::from_value(json!({
            "GET /events": {"stay_open": true, "stream": [
                {"event": "progress", "data": "{\"percent\": 20}", "id": "8"},
                {"data": "two\nlines", "delay_ms": 20}
            ]},
            "GET /users": {"body": []}
        }))?;
        let server = HttpServer::start(&replies)?;
        let address = server.address;
        let mut events = TcpStream::connect(address)?;
        events.set_read_timeout(Some(Duration::from_secs(5)))?;
        events.write_all(b"GET /events HTTP/1.1\r\n\r\n")?;
        let mut text = String::new();
        let mut reader = BufReader::new(events);
        while !text.contains("data: two\ndata: lines\n") {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line)?, 0, "{text}");
            text.push_str(&line);
        }
        assert!(text.contains("text/event-stream"), "{text}");
        assert!(
            text.contains("event: progress\ndata: {\"percent\": 20}\nid: 8\n\n"),
            "{text}"
        );
        // The stream is still open, and another request is answered meanwhile.
        let users = reqwest::blocking::get(format!("http://{address}/users"))?;
        assert_eq!(users.status().as_u16(), 200);
        drop(server);
        Ok(())
    }

    #[test]
    fn the_http_server_answers_known_paths_and_stops() -> Result<(), Box<dyn std::error::Error>> {
        let replies = serde_json::from_value(json!({"GET /users": {"body": [{"id": 1}]}}))?;
        let server = HttpServer::start(&replies)?;
        let address = server.address;
        let get = |path: &str| reqwest::blocking::get(format!("http://{address}{path}"));
        let found = get("/users?page=1")?;
        assert_eq!(found.status().as_u16(), 200);
        assert_eq!(found.text()?, r#"[{"id":1}]"#);
        assert_eq!(get("/nope")?.status().as_u16(), 404);
        drop(server);
        assert!(get("/users").is_err());
        Ok(())
    }
}
