//! Runs the worker as the editor does. This program is the adapter too, when it is started with
//! an argument, so the tests have no harness.
use neruvik_debugger::{
    ACT, Act, Action, Breakpoint, END, Exceptions, Lines, NEXT, PLUGIN, START, Start, Started,
    State, Tool, Update, View, identity,
};
use neruvik_plugin_api::debuggers::Dialect;
use neruvik_plugin_host::{BundledPlugin, Client, Effect, Error, Host, RequestOptions, Status};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(20);

fn main() {
    if let Some(way) = std::env::args().nth(1)
        && ["adapter", "stubborn"].contains(&&*way)
    {
        return adapter(way == "stubborn");
    }
    a_program_stops_goes_on_and_ends();
    a_reason_comes_back_when_nothing_starts();
    nothing_stays_behind();
}

fn say(message: &Value) {
    let body = message.to_string();
    let mut output = std::io::stdout().lock();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("an output");
    output.flush().expect("an output");
}

/// A program of two lines that stops at each breakpoint. Without an input it ends, or not.
fn adapter(stubborn: bool) {
    let mut input = std::io::stdin().lock();
    let (mut line, mut stops) = (0, Vec::new());
    loop {
        let mut header = String::new();
        if input.read_line(&mut header).unwrap_or(0) == 0 {
            if stubborn {
                std::thread::sleep(Duration::from_secs(60));
            }
            return;
        }
        let length = header.trim().rsplit(' ').next().expect("a length");
        let mut body = vec![0; length.parse::<usize>().expect("a length") + 2];
        input.read_exact(&mut body).expect("a message");
        let message: Value = serde_json::from_slice(&body).expect("JSON");
        let command = message["command"].as_str().unwrap_or_default();
        let body = match command {
            "initialize" => json!({"supportsSetVariable": true}),
            "setBreakpoints" => {
                stops = message["arguments"]["breakpoints"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                Value::Null
            }
            "stackTrace" => json!({"stackFrames": [{"id": 1, "name": "main", "line": line,
                "source": {"path": std::env::current_dir().expect("one").join("a.txt")}}]}),
            "scopes" => json!({"scopes": [{"name": "Locals", "variablesReference": 1}]}),
            "variables" => json!({"variables": [{"name": "line", "value": line.to_string()}]}),
            "evaluate" => json!({"result": message["arguments"]["expression"]}),
            _ => Value::Null,
        };
        say(
            &json!({"type": "response", "request_seq": message["seq"], "success": true, "body": body}),
        );
        match command {
            "initialize" => say(&json!({"type": "event", "event": "initialized"})),
            "configurationDone" | "continue" => {
                let mut lines = stops.iter().filter_map(|stop| stop["line"].as_i64());
                if let Some(next) = lines.find(|stop| *stop > line) {
                    line = next;
                    say(&json!({"type": "event", "event": "stopped",
                        "body": {"reason": "breakpoint", "threadId": 1}}));
                } else {
                    say(&json!({"type": "event", "event": "output", "body": {"output": "bye\n"}}));
                    say(&json!({"type": "event", "event": "exited", "body": {"exitCode": 3}}));
                }
            }
            "disconnect" if !stubborn => return,
            _ => {}
        }
    }
}

struct Worker {
    host: Host,
    client: Client,
    root: PathBuf,
    view: View,
    acts: u64,
    _project: tempfile::TempDir,
    _install: tempfile::TempDir,
}

fn options() -> RequestOptions<'static> {
    RequestOptions {
        locale: "en",
        timeout: PATIENCE,
        effect: Effect::ReadOnly,
    }
}

fn lines(numbers: &[usize]) -> Lines {
    let numbers = numbers.iter();
    numbers.map(|line| (*line, Breakpoint::default())).collect()
}

impl Worker {
    fn new() -> Self {
        let install = tempfile::tempdir().expect("install");
        let executable = format!("{PLUGIN}{}", std::env::consts::EXE_SUFFIX);
        let there = install.path().join(&executable);
        std::fs::copy(env!("CARGO_BIN_EXE_neruvik-debugger"), there).expect("worker");
        let identity = identity();
        let manifest = json!({"id": identity.id, "name": "Debugger", "version": "0.1.0",
            "protocol_version": identity.protocol_version, "capabilities": identity.capabilities,
            "executable": executable});
        let there = install.path().join(format!("{PLUGIN}.json"));
        std::fs::write(there, manifest.to_string()).expect("manifest");
        let project = tempfile::tempdir().expect("project");
        let host = Host::installed_bundled_at(
            BundledPlugin::new(PLUGIN, identity),
            install.path().to_path_buf(),
        );
        Self {
            client: host.client(),
            host,
            root: project.path().to_path_buf(),
            view: View::new("a.txt".into()),
            acts: 0,
            _project: project,
            _install: install,
        }
    }

    fn start(&mut self, session: u64, command: &[&str]) -> Result<u32, Error> {
        let start = Start {
            session,
            root: self.root.clone(),
            adapter: Tool {
                command: command.iter().map(ToString::to_string).collect(),
                variables: std::env::vars().collect(),
                directory: self.root.clone(),
            },
            launch: json!({"program": "a.txt"}),
            dialect: Dialect::default(),
            counted: None,
            listens: false,
            program: "a.txt".into(),
            breakpoints: BTreeMap::from([(self.root.join("a.txt"), lines(&[1]))]),
            exceptions: Exceptions::default(),
            watches: vec!["line + 1".into()],
            locale: "en".into(),
        };
        self.view = View::new("a.txt".into());
        let started: Started = self.client.invoke(START, &start, options())?;
        Ok(started.adapter.expect("a process"))
    }

    fn start_self(&mut self, session: u64, way: &str) -> u32 {
        let program = std::env::current_exe().expect("this program");
        let program = program.to_str().expect("a path");
        self.start(session, &[program, way]).expect("an adapter")
    }

    fn act(&mut self, session: u64, action: Action) {
        self.acts += 1;
        let act = Act {
            session,
            number: self.acts,
            action,
        };
        self.client
            .invoke::<()>(ACT, &act, options())
            .expect("an answer");
    }

    fn follow(&mut self, session: u64, done: impl Fn(&View) -> bool) {
        while !done(&self.view) {
            let update: Update = self
                .client
                .invoke(NEXT, &session, options())
                .unwrap_or_else(|error| panic!("{error:?} {:?}", self.view));
            assert!(!update.ended);
            self.view.take(update);
        }
    }
}

fn value<'a>(view: &'a View, name: &str) -> Option<&'a str> {
    let mut rows = view.variables.iter();
    rows.find(|row| row.name == name).map(|row| &*row.value)
}

fn a_program_stops_goes_on_and_ends() {
    let mut worker = Worker::new();
    worker.start_self(1, "adapter");
    worker.follow(1, |view| value(view, "line") == Some("2"));
    assert!(matches!(&worker.view.state, State::Stopped { reason, .. } if reason == "breakpoint"));
    assert!(worker.view.frames[0].own);
    worker.follow(1, |view| value(view, "line + 1") == Some("line + 1"));
    assert!(worker.view.abilities.changes);

    // A breakpoint that comes now counts at once, and the editor has cleared its view.
    let file = worker.root.join("a.txt");
    let lines = lines(&[1, 6]);
    worker.act(1, Action::Breakpoints { file, lines });
    worker.act(1, Action::Command("continue".into()));
    worker.view.go_on();
    worker.follow(1, |view| value(view, "line") == Some("7"));
    worker.act(1, Action::Ask("1".into()));
    worker.follow(1, |view| view.output == "> 1\n1\n");
    worker.act(1, Action::Command("continue".into()));
    worker.view.go_on();
    worker.follow(1, |view| matches!(view.state, State::Ended(_)));
    assert!(worker.view.output.ends_with("bye\n"));
    assert!(matches!(&worker.view.state, State::Ended(why) if why.contains("code 3")));

    worker
        .client
        .invoke::<()>(END, &1, options())
        .expect("over");
    let update: Update = worker
        .client
        .invoke(NEXT, &1, options())
        .expect("an answer");
    assert!(update.ended);
}

fn a_reason_comes_back_when_nothing_starts() {
    let mut worker = Worker::new();
    let error = worker.start(1, &["neruvik-no-such-program", "x"]);
    assert!(
        matches!(&error, Err(Error::Backend(reason)) if reason.contains("neruvik-no-such-program x")),
        "{error:?}"
    );
}

/// Whether a process is there and not only its number.
#[cfg(target_os = "linux")]
fn runs(process: u32) -> bool {
    let stat = std::fs::read_to_string(Path::new("/proc").join(process.to_string()).join("stat"));
    stat.is_ok_and(|stat| !stat.contains(") Z "))
}

#[cfg(target_os = "linux")]
fn nothing_stays_behind() {
    let gone = |process: u32, limit: u64| {
        let end = Instant::now() + Duration::from_secs(limit);
        while runs(process) {
            assert!(Instant::now() < end, "the adapter still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let mut worker = Worker::new();
    // One session takes the place of another, and ends an adapter that does not want to.
    let first = worker.start_self(1, "stubborn");
    let second = worker.start_self(2, "stubborn");
    assert!(!runs(first) && runs(second));
    worker
        .client
        .invoke::<()>(END, &2, options())
        .expect("over");
    assert!(!runs(second));

    // The worker is gone at once, and the adapter notices.
    let third = worker.start_self(3, "adapter");
    let Status::Running { pid, .. } = worker.host.status() else {
        panic!("{:?}", worker.host.status());
    };
    let killed = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
    assert!(killed.is_ok_and(|status| status.success()));
    gone(third, 10);
    worker.view.state = State::Starting;
    let lost = worker.client.invoke::<Update>(NEXT, &3, options());
    assert!(lost.is_err());

    // The next one works, and closing the editor ends it too.
    worker.host.restart();
    worker.client = worker.host.client();
    let fourth = worker.start_self(4, "stubborn");
    drop(worker);
    gone(fourth, 2);
}

#[cfg(not(target_os = "linux"))]
fn nothing_stays_behind() {
    let _ = (Path::new("/"), Instant::now(), Status::Disabled);
    let mut worker = Worker::new();
    worker.start_self(1, "stubborn");
    worker.start_self(2, "adapter");
    worker
        .client
        .invoke::<()>(END, &2, options())
        .expect("over");
    worker.host.stop();
}
