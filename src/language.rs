use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Mutex, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use url::Url;

pub fn server(path: &Path) -> Option<(&'static str, &'static [&'static str])> {
    Some(match path.extension()?.to_str()? {
        "rs" => ("rust", &["rust-analyzer"]),
        "php" => ("php", &["phpactor", "language-server"]),
        "go" => ("go", &["gopls"]),
        "ts" | "mts" | "cts" => ("typescript", &["typescript-language-server", "--stdio"]),
        "tsx" => (
            "typescriptreact",
            &["typescript-language-server", "--stdio"],
        ),
        "js" | "mjs" | "cjs" => ("javascript", &["typescript-language-server", "--stdio"]),
        "jsx" => (
            "javascriptreact",
            &["typescript-language-server", "--stdio"],
        ),
        "html" => ("html", &["vscode-html-language-server", "--stdio"]),
        "css" => ("css", &["vscode-css-language-server", "--stdio"]),
        "scss" => ("scss", &["vscode-css-language-server", "--stdio"]),
        "json" => ("json", &["vscode-json-language-server", "--stdio"]),
        "vue" => ("vue", &["vue-language-server", "--stdio"]),
        "svelte" => ("svelte", &["svelteserver", "--stdio"]),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Location {
    pub uri: Url,
    pub range: Range,
}

/// Decode both ordinary LSP locations and the links returned by some definition providers.
pub(super) fn locations(result: &Value) -> impl Iterator<Item = Location> + '_ {
    let items = result
        .as_array()
        .map_or_else(|| std::slice::from_ref(result), Vec::as_slice);
    items.iter().filter_map(|item| {
        if let Some(target) = item.get("targetUri") {
            Some(Location {
                uri: Url::deserialize(target).ok()?,
                range: Range::deserialize(&item["targetSelectionRange"]).ok()?,
            })
        } else {
            Location::deserialize(item).ok()
        }
    })
}

pub fn position(text: &str, chars: usize) -> Position {
    let mut pos = Position::default();
    for c in text.chars().take(chars) {
        if c == '\n' {
            pos.line += 1;
            pos.character = 0;
        } else {
            pos.character += c.len_utf16();
        }
    }
    pos
}

pub fn offset(text: &str, pos: Position) -> usize {
    let mut units = 0;
    let mut line = 0;
    for (index, c) in text.chars().enumerate() {
        if line == pos.line {
            if units >= pos.character || c == '\n' {
                return index;
            }
            units += c.len_utf16();
        }
        if c == '\n' {
            line += 1;
        }
    }
    text.chars().count()
}

pub(super) fn uri(path: &Path) -> io::Result<Url> {
    #[cfg(windows)]
    let path = {
        use std::path::Prefix;
        let mut parts = path.components();
        match parts.next() {
            Some(std::path::Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::VerbatimDisk(drive) => {
                    std::path::PathBuf::from(format!("{}:\\", char::from(drive)))
                        .join(parts.as_path())
                }
                Prefix::VerbatimUNC(host, share) => std::path::PathBuf::from(r"\\")
                    .join(host)
                    .join(share)
                    .join(parts.as_path()),
                _ => path.to_path_buf(),
            },
            _ => path.to_path_buf(),
        }
    };
    Url::from_file_path(path).map_err(|()| io::Error::other(t!("language.error.bad_path")))
}

/// How long a server gets to answer `shutdown`, and then to exit after `exit`; also
/// how long stopping waits for the rest of its stderr to reach its log.
const STOP_WAIT: Duration = neruvik_plugin_host::lifecycle::SHUTDOWN_GRACE;
/// How long after a server's process ended its replies already written are still read,
/// such as an error to initialize.
pub const EXIT_GRACE: Duration = Duration::from_millis(200);
/// A log grows to this size, then moves to `.1` and starts again.
const LOG_LIMIT: u64 = 1024 * 1024;

/// Where the stderr of server `name` goes: `.neruvik/logs/lsp-<name>.log` in the
/// project. Each server has its own name, also two started through one program.
pub fn log_path(root: &Path, name: &str) -> PathBuf {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    root.join(neruvik::DATA_DIR)
        .join("logs")
        .join(format!("lsp-{name}.log"))
}

#[derive(Clone, Copy)]
pub(super) enum Protocol {
    LanguageServer,
    ExtensionHost,
}

impl Protocol {
    fn read(self, reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
        match self {
            Self::LanguageServer => read_body(reader).map(Some),
            Self::ExtensionHost => neruvik_plugin_api::frame::read(reader),
        }
    }

    fn write(self, writer: &mut impl Write, body: &str) -> io::Result<()> {
        match self {
            Self::LanguageServer => {
                write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len())?;
                writer.flush()
            }
            Self::ExtensionHost => neruvik_plugin_api::frame::write_body(writer, body.as_bytes()),
        }
    }
}

pub struct Client {
    /// `None` only while the client is being stopped.
    process: Option<Process>,
    input: mpsc::SyncSender<String>,
    pub messages: Receiver<Value>,
    pub ready: bool,
    pub sync_kind: u64,
    /// What the server said it can do, in its reply to initialize.
    pub capabilities: Value,
    documents: HashMap<Url, (i64, String)>,
    /// When the server's process was seen to end.
    ended: Cell<Option<Instant>>,
}

impl Client {
    /// Start server `name`, a key that tells it apart from the others, such as its log.
    pub fn start(
        root: &Path,
        name: &str,
        command: &[String],
        ctx: egui::Context,
    ) -> io::Result<Self> {
        let root_uri = uri(root)?;
        let (program, args) = command
            .split_first()
            .ok_or_else(|| io::Error::other(t!("language.error.no_command")))?;
        let mut command = crate::workspace::tool(program);
        command.args(args).current_dir(root);
        let mut client = Self::launch(
            &mut command,
            log_path(root, name),
            Protocol::LanguageServer,
            ctx,
        )?;
        client.send(json!({"id":0,"method":"initialize","params":{
            "processId":std::process::id(),"rootUri":root_uri,
            "workspaceFolders":[{"uri":root_uri,"name":root.file_name().unwrap_or_default().to_string_lossy()}],
            "capabilities":{"general":{"positionEncodings":["utf-16"]},
                "workspace":{"applyEdit":true,"workspaceEdit":{"documentChanges":true}},
                "textDocument":{"completion":{"completionItem":{"snippetSupport":false,"documentationFormat":["markdown","plaintext"]}},"callHierarchy":{"dynamicRegistration":false},
                "hover":{"contentFormat":["markdown","plaintext"]},
                "implementation":{"dynamicRegistration":false,"linkSupport":true},
                "formatting":{"dynamicRegistration":false},
                "foldingRange":{"dynamicRegistration":false,"lineFoldingOnly":true},
                "codeAction":{"dynamicRegistration":false,"isPreferredSupport":true,"disabledSupport":true,
                    "codeActionLiteralSupport":{"codeActionKind":{"valueSet":["","quickfix","refactor","refactor.extract","refactor.inline","refactor.rewrite","source","source.organizeImports"]}}}}}
        }}))?;
        Ok(client)
    }

    /// Whether this server advertised `textDocument/implementation` during initialization.
    pub(super) fn supports_implementation(&self) -> bool {
        matches!(
            self.capabilities["implementationProvider"],
            Value::Bool(true) | Value::Object(_)
        )
    }

    /// Whether this server advertised `textDocument/prepareCallHierarchy` during initialization.
    pub(super) fn supports_call_hierarchy(&self) -> bool {
        matches!(
            self.capabilities["callHierarchyProvider"],
            Value::Bool(true) | Value::Object(_)
        )
    }

    /// Start a process using Content-Length framing and the shared shutdown sequence.
    pub(super) fn launch(
        command: &mut std::process::Command,
        log: PathBuf,
        protocol: Protocol,
        ctx: egui::Context,
    ) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Its own group, so stopping it also ends the helper processes it started.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        let (mut child, job) = windows::spawn(command)?;
        #[cfg(not(windows))]
        let mut child = command.spawn()?;
        // Disconnected once everything the server wrote to stderr is in its log.
        let (writing, logged) = mpsc::channel::<()>();
        if let Some(stderr) = child.stderr.take() {
            thread::spawn(move || {
                keep_log(stderr, &log);
                drop(writing);
            });
        }
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other(t!("language.error.no_stdin")))?;
        let mut reader = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other(t!("language.error.no_stdout")))?,
        );
        let ctx_for_exit = ctx.clone();
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(body)) = protocol.read(&mut reader) {
                let message = match serde_json::from_slice(&body) {
                    Ok(message) => message,
                    Err(error) if matches!(protocol, Protocol::ExtensionHost) => {
                        eprintln!("Discarded malformed extension host JSON: {error}");
                        continue;
                    }
                    Err(_) => break,
                };
                if tx.send(message).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
            ctx.request_repaint();
        });
        let (input, writes) = mpsc::sync_channel::<String>(64);
        std::thread::spawn(move || {
            while let Ok(body) = writes.recv() {
                if protocol.write(&mut stdin, &body).is_err() {
                    break;
                }
            }
        });
        #[cfg(unix)]
        let exited = watch(&child, ctx_for_exit);
        #[cfg(windows)]
        let exited = match watch(&child, ctx_for_exit) {
            Ok(exited) => exited,
            // Without a job nothing else would end it.
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let process = Process {
            installation: None,
            #[cfg(unix)]
            id: child.id(),
            exited,
            logged,
            child,
            #[cfg(windows)]
            job,
        };
        Ok(Self {
            process: Some(process),
            input,
            messages,
            ready: false,
            sync_kind: 1,
            capabilities: Value::Null,
            documents: HashMap::new(),
            ended: Cell::new(None),
        })
    }

    pub fn send(&mut self, mut message: Value) -> io::Result<()> {
        message["jsonrpc"] = json!("2.0");
        let body = message.to_string();
        self.input.try_send(body).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
            mpsc::TrySendError::Disconnected(_) => io::ErrorKind::BrokenPipe.into(),
        })
    }

    pub(super) fn retain_installation(&mut self, directory: tempfile::TempDir) {
        if let Some(process) = &mut self.process {
            process.installation = Some(directory);
        }
    }

    pub fn sync(&mut self, path: &Path, language: &str, text: &str) -> io::Result<Url> {
        let uri = uri(path)?;
        if let Some((version, previous)) = self.documents.get(&uri) {
            if previous != text {
                let version = version + 1;
                let end = position(previous, previous.chars().count());
                let changes = if self.sync_kind == 2 {
                    json!([{"range":{"start":{"line":0,"character":0},"end":{"line":end.line,"character":end.character}},"text":text}])
                } else {
                    json!([{"text":text}])
                };
                if self.sync_kind != 0 {
                    self.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":version},"contentChanges":changes}}))?;
                }
                self.documents.insert(uri.clone(), (version, text.into()));
            }
        } else {
            self.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":language,"version":1,"text":text}}}))?;
            self.documents.insert(uri.clone(), (1, text.into()));
        }
        Ok(uri)
    }

    pub fn close(&mut self, path: &Path) -> io::Result<()> {
        let uri = uri(path)?;
        if self.documents.remove(&uri).is_some() {
            self.send(
                json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}),
            )?;
        }
        Ok(())
    }
}

impl Client {
    /// Whether the server's process ended at least [`EXIT_GRACE`] ago, so what it wrote
    /// before has been read. Its output may stay open after that, held by a helper
    /// process it started, so this does not wait for the end of it.
    pub fn exited(&self) -> bool {
        if self.ended.get().is_none()
            && self
                .process
                .as_ref()
                .is_none_or(|process| process.exited.try_recv() != Err(TryRecvError::Empty))
        {
            self.ended.set(Some(Instant::now()));
        }
        self.ended
            .get()
            .is_some_and(|ended| ended.elapsed() >= EXIT_GRACE)
    }

    /// Whether the process ended but [`EXIT_GRACE`] has not passed yet.
    pub fn exiting(&self) -> bool {
        !self.exited() && self.ended.get().is_some()
    }

    /// What stopping needs, taken out of the client so it can run on another thread.
    fn take_stop(&mut self) -> Option<Stop> {
        let process = self.process.take()?;
        let (_, empty) = mpsc::channel();
        Some(Stop {
            process,
            input: self.input.clone(),
            messages: std::mem::replace(&mut self.messages, empty),
        })
    }
}

/// Servers being stopped in the background, which closing the window waits for.
static STOPPING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Stop servers the way LSP expects, all at once, and return when they and the ones
/// still stopping in the background are gone: for closing the window, when no thread
/// may be left behind.
pub fn stop_all(clients: impl IntoIterator<Item = Client>) {
    let mut threads: Vec<_> = clients
        .into_iter()
        .filter_map(|mut client| client.take_stop())
        .map(|stop| thread::spawn(move || stop.run()))
        .collect();
    threads.extend(std::mem::take(
        &mut *STOPPING.lock().unwrap_or_else(PoisonError::into_inner),
    ));
    for thread in threads {
        let _ = thread.join();
    }
}

impl Drop for Client {
    /// Stop the server in the background, so closing a project does not wait for it.
    fn drop(&mut self) {
        if let Some(stop) = self.take_stop() {
            let thread = thread::spawn(move || stop.run());
            let mut stopping = STOPPING.lock().unwrap_or_else(PoisonError::into_inner);
            stopping.retain(|thread| !thread.is_finished());
            stopping.push(thread);
        }
    }
}

/// A server's process, watched by its own thread.
struct Process {
    /// Keep a staged extension available through deactivation and process cleanup.
    installation: Option<tempfile::TempDir>,
    /// Names the server's process group, which stopping signals.
    #[cfg(unix)]
    id: u32,
    /// Disconnected once the process ended.
    exited: Receiver<()>,
    /// Disconnected once the server's stderr is all in its log.
    logged: Receiver<()>,
    /// Kept until the server's processes were ended, so its id cannot be given to
    /// another process before: on Unix it is not reaped, on Windows its handle stays
    /// open.
    child: Child,
    /// Holds every process the server starts, also when the server itself has ended.
    #[cfg(windows)]
    job: windows::Job,
}

/// Notice on its own thread that `child` ended, without reaping it, and wake the UI
/// then.
#[cfg(unix)]
fn watch(child: &Child, ctx: egui::Context) -> Receiver<()> {
    let id = child.id();
    let (ended, exited) = mpsc::channel::<()>();
    thread::spawn(move || {
        loop {
            // SAFETY: a zeroed siginfo_t is a valid buffer for waitid to fill.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: `info` is a writable siginfo_t; WNOWAIT leaves the process
            // unreaped.
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    id,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if result == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break;
            }
        }
        drop(ended);
        ctx.request_repaint();
    });
    exited
}

/// Notice on its own thread that `child` ended, through a copy of its handle, and wake
/// the UI then.
#[cfg(windows)]
fn watch(child: &Child, ctx: egui::Context) -> io::Result<Receiver<()>> {
    use std::os::windows::io::AsHandle;
    let handle = child.as_handle().try_clone_to_owned()?;
    let (ended, exited) = mpsc::channel::<()>();
    thread::spawn(move || {
        windows::wait(&handle);
        drop(ended);
        ctx.request_repaint();
    });
    Ok(exited)
}

struct Stop {
    process: Process,
    input: mpsc::SyncSender<String>,
    messages: Receiver<Value>,
}

impl Stop {
    /// `shutdown`, then `exit`, each with [`STOP_WAIT`]; whatever is left of the
    /// server's processes after that is ended.
    fn run(self) {
        let id = "neruvik-shutdown";
        neruvik_plugin_host::lifecycle::shutdown(
            |method| {
                let mut message = json!({"jsonrpc":"2.0","method":method});
                if method == "shutdown" {
                    message["id"] = json!(id);
                }
                self.input.try_send(message.to_string()).is_ok()
            },
            |deadline| wait_for_reply(&self.messages, id, deadline),
            |deadline| {
                let _ = self
                    .process
                    .exited
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()));
            },
        );
        end_all(self.process);
    }
}

/// Read `messages` until the reply to `id` or `deadline`, whichever comes first. A
/// server that keeps talking does not hold this past the deadline.
fn wait_for_reply(messages: &Receiver<Value>, id: &str, deadline: Instant) {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match messages.recv_timeout(left) {
            Ok(message) if message["id"] == id => break,
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// End the server and every process it started, whether the server is still running
/// or not.
fn end_all(mut process: Process) {
    // The server is not reaped yet, so the group id still names its group.
    #[cfg(unix)]
    if let Ok(group) = libc::pid_t::try_from(process.id) {
        // SAFETY: killpg takes plain integers and touches no memory of this process.
        if unsafe { libc::killpg(group, libc::SIGTERM) } == 0 {
            thread::sleep(Duration::from_millis(100));
            // SAFETY: as above.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
    }
    #[cfg(windows)]
    {
        process.job.terminate();
    }
    let _ = process.child.kill();
    // The watcher stops waiting before the id is freed, so it never waits for another
    // process that gets it.
    let _ = process.exited.recv_timeout(STOP_WAIT);
    let _ = process.child.wait();
    // The last of a crash can still be in the pipe. A helper started outside the group
    // or job may hold stderr open, so this waits only so long.
    let _ = process.logged.recv_timeout(STOP_WAIT);
    drop(process.installation);
}

#[cfg(windows)]
pub(crate) mod windows {
    use std::{
        io,
        os::windows::{io::AsRawHandle, process::CommandExt},
        process::{Child, Command},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, INFINITE, OpenThread, ResumeThread,
                THREAD_SUSPEND_RESUME, WaitForSingleObject,
            },
        },
    };

    /// Start `command` suspended, put it in a new job and only then let it run, so every
    /// process it starts is in the job too. A server that cannot be put in a job does
    /// not run: once it exited, nothing could end what it started.
    pub fn spawn(command: &mut Command) -> io::Result<(Child, Job)> {
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        let started = Job::with(&child)
            .ok_or_else(|| io::Error::other(t!("language.error.no_job")))
            .and_then(|job| resume(child.id()).map(|()| job));
        match started {
            Ok(job) => Ok((child, job)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    /// Block until the process behind `handle` ends.
    pub fn wait(handle: &std::os::windows::io::OwnedHandle) {
        // SAFETY: the handle is open for the duration of the call.
        unsafe { WaitForSingleObject(handle.as_raw_handle(), INFINITE) };
    }

    /// Resume the threads of a process started suspended: its main thread.
    fn resume(process: u32) -> io::Result<()> {
        // SAFETY: a thread snapshot of the whole system takes no pointers.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a zeroed THREADENTRY32 is valid once its size is set.
        let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
        entry.dwSize = u32::try_from(std::mem::size_of::<THREADENTRY32>()).unwrap_or(u32::MAX);
        let mut resumed = 0;
        // SAFETY: the snapshot is open and `entry` is a writable THREADENTRY32.
        let mut more = unsafe { Thread32First(snapshot, &raw mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == process {
                // SAFETY: opening a thread by id takes no pointers.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // SAFETY: the thread handle is open until it is closed below.
                    if unsafe { ResumeThread(thread) } != u32::MAX {
                        resumed += 1;
                    }
                    // SAFETY: as above.
                    unsafe { CloseHandle(thread) };
                }
            }
            // SAFETY: as for Thread32First.
            more = unsafe { Thread32Next(snapshot, &raw mut entry) } != 0;
        }
        // SAFETY: the snapshot is open and closed only here.
        unsafe { CloseHandle(snapshot) };
        if resumed == 0 {
            return Err(io::Error::other(t!("language.error.not_resumed")));
        }
        Ok(())
    }

    /// A Windows job holding a server and the processes it starts; closing it, also
    /// when Neruvik itself ends, ends them all.
    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}

    impl Job {
        /// Put `child` in a new job. Processes it started before this are not in it,
        /// which is why [`spawn`] starts it suspended.
        fn with(child: &Child) -> Option<Self> {
            // SAFETY: no security attributes and no name are valid arguments.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let job = Self(handle);
            // SAFETY: a zeroed limit structure is valid; only the flag below is set.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(std::mem::size_of_val(&limits)).ok()?;
            // SAFETY: the pointer and size describe `limits`, which outlives the call.
            let limited = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    size,
                )
            };
            // SAFETY: both handles are open for the duration of the call.
            let assigned = unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) };
            (limited != 0 && assigned != 0).then_some(job)
        }

        pub fn terminate(&self) {
            // SAFETY: the handle is open until drop.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is open and closed only here.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Add a server's stderr to its log, moving a full log to `.1` so the newest output
/// stays. A restart adds to the log, so what a crashed server wrote is kept. Output that
/// cannot be written is skipped; stderr is still drained.
fn keep_log(mut stderr: impl Read, path: &Path) {
    let mut buffer = [0; 8192];
    while let Ok(count) = stderr.read(&mut buffer) {
        if count == 0 {
            break;
        }
        append_log(path, &buffer[..count]);
    }
}

/// Held while a log is written to, by one server at a time.
static LOG_WRITING: Mutex<()> = Mutex::new(());

/// Add `bytes` to a log. The log is opened, checked and rotated each time, one writer at
/// a time: a server that stopped can still be writing what it left in its pipe while
/// the one that replaced it writes too, and the size is that of the file now, not what
/// one of them wrote. While a full log cannot be moved aside, nothing is added to it.
fn append_log(path: &Path, bytes: &[u8]) {
    let _one = LOG_WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(mut file) = open_log(path) else {
        return;
    };
    if file
        .metadata()
        .is_ok_and(|metadata| metadata.len() >= LOG_LIMIT)
    {
        drop(file);
        // Its folders were checked by open_log just above.
        if fs::rename(path, path.with_extension("log.1")).is_err() {
            return;
        }
        let Some(fresh) = open_log(path) else {
            return;
        };
        file = fresh;
    }
    let _ = file.write_all(bytes);
}

/// Open a log for adding. Like the rest of `.neruvik`, its folders and the log must be
/// real, not links: a cloned project could otherwise point them anywhere, and a server
/// started while typing would write there.
fn open_log(path: &Path) -> Option<fs::File> {
    let logs = path.parent()?;
    for folder in [logs.parent()?, logs] {
        match fs::symlink_metadata(folder) {
            Ok(metadata) if metadata.is_dir() => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::create_dir(folder) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && fs::symlink_metadata(folder).ok()?.is_dir() => {}
                Err(_) => return None,
            },
            Ok(_) | Err(_) => return None,
        }
    }
    if fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_file()) {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    // A link made after the check above is still not followed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path).ok()
}

pub(crate) fn read_message(reader: &mut impl BufRead) -> io::Result<Value> {
    Ok(serde_json::from_slice(&read_body(reader)?)?)
}

fn read_body(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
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
    let size = length
        .filter(|n| *n <= 32 * 1024 * 1024)
        .ok_or_else(|| io::Error::other(t!("language.error.bad_frame")))?;
    let mut body = vec![0; size];
    reader.read_exact(&mut body)?;
    Ok(body)
}

/// Tests that start servers run one at a time: closing the window joins every stop
/// still running in the background, theirs too.
#[cfg(test)]
pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_cursor_round_trip() {
        let text = "ó😺\n$zmienna";
        assert_eq!(
            position(text, 2),
            Position {
                line: 0,
                character: 3
            }
        );
        assert_eq!(
            offset(
                text,
                Position {
                    line: 1,
                    character: 2
                }
            ),
            5
        );
    }
    #[test]
    fn reads_consecutive_lsp_frames() {
        let mut messages = &b"Content-Length: 2\r\n\r\n{}content-length: 4\r\n\r\nnull"[..];
        assert_eq!(read_message(&mut messages).unwrap(), json!({}));
        assert_eq!(read_message(&mut messages).unwrap(), Value::Null);
    }

    /// A server in `sh` that starts a helper process, logs to stderr and writes the
    /// methods it receives to `received`. With `polite`, it answers `shutdown` and
    /// leaves on `exit`, but its helper stays; otherwise it ignores everything.
    #[cfg(unix)]
    fn fake_server(dir: &Path, polite: bool) -> io::Result<Vec<String>> {
        use std::os::unix::fs::PermissionsExt;
        let protocol = r#"
while IFS= read -r line; do
  line=$(printf %s "$line" | tr -d '\r')
  case "$line" in
    Content-Length:*) length=$(printf %s "$line" | tr -dc 0-9) ;;
    "")
      body=$(dd bs=1 count="$length" 2>/dev/null)
      method=$(printf %s "$body" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
      echo "$method" >> "$2"
      case "$method" in
        shutdown)
          reply='{"jsonrpc":"2.0","id":"neruvik-shutdown","result":null}'
          printf 'Content-Length: %d\r\n\r\n%s' "${#reply}" "$reply" ;;
        exit) exit 0 ;;
      esac ;;
  esac
done
"#;
        let script = format!(
            "#!/bin/sh\nsleep 1000 &\necho $! > \"$1\"\necho started >&2\n{}\n",
            if polite { protocol } else { "cat > /dev/null" }
        );
        let path = dir.join("server.sh");
        fs::write(&path, script)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        // Run through sh rather than exec'd: a file just written can be busy for exec
        // on Linux while another test forks.
        Ok(vec![
            "/bin/sh".into(),
            path.display().to_string(),
            dir.join("helper.pid").display().to_string(),
            dir.join("received").display().to_string(),
        ])
    }

    #[cfg(unix)]
    fn wait_for(what: impl Fn() -> bool) -> bool {
        wait_for_up_to(Duration::from_secs(3), what)
    }

    fn wait_for_up_to(limit: Duration, what: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if what() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Whether the helper runs. The shell creates `helper.pid` before it writes the
    /// pid, so an empty or partly written file means not started yet.
    #[cfg(unix)]
    fn helper_alive(dir: &Path) -> bool {
        fs::read_to_string(dir.join("helper.pid"))
            .ok()
            .and_then(|pid| pid.trim().parse::<libc::pid_t>().ok())
            // SAFETY: signal 0 only checks that the process exists.
            .is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
    }

    #[cfg(unix)]
    #[test]
    fn stopping_asks_the_server_to_shut_down_and_ends_its_helpers() -> io::Result<()> {
        let _serial = one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let command = fake_server(root, true)?;
        let client = Client::start(root, "fake", &command, egui::Context::default())?;
        assert!(wait_for(|| helper_alive(root)));

        stop_all([client]);
        let received = fs::read_to_string(root.join("received"))?;
        assert_eq!(
            received.lines().collect::<Vec<_>>(),
            ["initialize", "shutdown", "exit"]
        );
        assert!(
            wait_for(|| !helper_alive(root)),
            "the helper outlived its server"
        );
        let log = fs::read_to_string(log_path(root, "fake"))?;
        assert_eq!(log, "started\n");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_ignores_shutdown_is_ended_with_its_helpers() -> io::Result<()> {
        let _serial = one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let command = fake_server(root, false)?;
        let client = Client::start(root, "fake", &command, egui::Context::default())?;
        assert!(wait_for(|| helper_alive(root)));

        let started = Instant::now();
        stop_all([client]);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(
            wait_for(|| !helper_alive(root)),
            "the helper outlived its server"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn closing_the_window_waits_for_servers_stopping_in_the_background() -> io::Result<()> {
        let _serial = one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let command = fake_server(root, false)?;
        let client = Client::start(root, "fake", &command, egui::Context::default())?;
        assert!(wait_for(|| helper_alive(root)));

        let started = Instant::now();
        drop(client);
        stop_all(std::iter::empty());
        // A server that ignores shutdown gets both waits before it is ended.
        assert!(
            started.elapsed() >= STOP_WAIT * 2,
            "{:?}",
            started.elapsed()
        );
        assert!(
            wait_for(|| !helper_alive(root)),
            "the helper outlived its server"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_ended_server_keeps_its_id_until_its_group_was_signalled() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let _serial = one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let script = root.join("leaving.sh");
        // Its helper keeps the output open after the server is gone.
        fs::write(
            &script,
            "#!/bin/sh\nsleep 1000 &\necho $! > helper.pid\nexit 0\n",
        )?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))?;
        let command = vec!["/bin/sh".into(), script.display().to_string()];
        let client = Client::start(root, "fake", &command, egui::Context::default())?;
        let id = client.process.as_ref().map(|process| process.id);
        let pid = libc::pid_t::try_from(id.expect("a running server")).expect("a pid");
        // SAFETY: signal 0 only checks that the id is taken.
        let taken = || unsafe { libc::kill(pid, 0) } == 0;

        // What it wrote just before ending is still read for a moment.
        assert!(
            wait_for(|| client.exiting()),
            "the ended server was not noticed"
        );
        let noticed = Instant::now();
        assert!(wait_for(|| client.exited()));
        assert!(
            noticed.elapsed() >= EXIT_GRACE / 2,
            "{:?}",
            noticed.elapsed()
        );
        assert!(
            taken(),
            "the server was reaped before its group was signalled"
        );
        assert!(helper_alive(root));
        stop_all([client]);
        assert!(!taken(), "the server was not reaped after stopping");
        assert!(
            wait_for(|| !helper_alive(root)),
            "the helper outlived its server"
        );
        Ok(())
    }

    /// A server that starts a helper first thing and leaves at once: the helper is in
    /// the server's job and ends with it.
    #[cfg(windows)]
    #[test]
    fn a_helper_started_first_thing_ends_with_its_server_on_windows() -> io::Result<()> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, WAIT_OBJECT_0},
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        let _serial = one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let script = "$p = Start-Process -FilePath ping.exe -ArgumentList '-n','1000','127.0.0.1' \
            -NoNewWindow -PassThru; Set-Content -Path helper.pid -Value $p.Id; exit 0";
        let command: Vec<String> = [
            "powershell.exe",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ]
        .map(String::from)
        .into();
        let client = Client::start(root, "fake", &command, egui::Context::default())?;
        assert!(wait_for_up_to(Duration::from_secs(15), || {
            fs::read_to_string(root.join("helper.pid"))
                .is_ok_and(|pid| pid.trim().parse::<u32>().is_ok())
        }));
        let pid: u32 = fs::read_to_string(root.join("helper.pid"))?
            .trim()
            .parse()
            .expect("the helper's pid");
        // SAFETY: opening a process by id takes no pointers.
        let helper = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!helper.is_null(), "the helper is not running");
        assert!(
            wait_for_up_to(Duration::from_secs(15), || client.exited()),
            "the server did not leave"
        );

        stop_all([client]);
        // SAFETY: the handle is open until it is closed below.
        let ended = unsafe { WaitForSingleObject(helper, 3000) } == WAIT_OBJECT_0;
        // SAFETY: as above.
        unsafe { CloseHandle(helper) };
        assert!(ended, "the helper outlived its server");
        Ok(())
    }

    #[test]
    fn a_restarted_server_adds_to_the_log_of_the_one_before() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = log_path(temp.path(), "rust-analyzer");
        keep_log(&b"panicked at src/main.rs\n"[..], &path);
        keep_log(&b"started again\n"[..], &path);
        assert_eq!(
            fs::read_to_string(&path)?,
            "panicked at src/main.rs\nstarted again\n"
        );
        Ok(())
    }

    #[test]
    fn servers_started_through_one_program_keep_separate_logs() {
        let root = Path::new("/project");
        assert_ne!(log_path(root, "vue"), log_path(root, "svelte"));
        assert_eq!(
            log_path(root, "../x/y"),
            root.join(".neruvik/logs/lsp-___x_y.log")
        );
    }

    #[cfg(unix)]
    #[test]
    fn logs_are_not_written_through_links() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let outside = temp.path().join("outside");
        fs::create_dir_all(&outside)?;
        fs::write(outside.join("profile"), "kept\n")?;

        let linked_file = temp.path().join("linked-file");
        fs::create_dir_all(linked_file.join(".neruvik/logs"))?;
        let path = log_path(&linked_file, "rust-analyzer");
        symlink(outside.join("profile"), &path)?;
        keep_log(&b"from the server\n"[..], &path);
        assert_eq!(fs::read_to_string(outside.join("profile"))?, "kept\n");

        let linked_folder = temp.path().join("linked-folder");
        fs::create_dir_all(linked_folder.join(".neruvik"))?;
        symlink(&outside, linked_folder.join(".neruvik/logs"))?;
        keep_log(
            &b"from the server\n"[..],
            &log_path(&linked_folder, "rust-analyzer"),
        );
        assert!(!outside.join("lsp-rust-analyzer.log").exists());
        // Nor moved aside through one, however much the server writes.
        let full = vec![b'a'; usize::try_from(LOG_LIMIT).unwrap_or(usize::MAX)];
        fs::write(outside.join("lsp-rust-analyzer.log"), &full)?;
        keep_log(
            &vec![b'x'; full.len() + 10][..],
            &log_path(&linked_folder, "rust-analyzer"),
        );
        assert_eq!(fs::read(outside.join("lsp-rust-analyzer.log"))?, full);
        assert!(!outside.join("lsp-rust-analyzer.log.1").exists());

        let linked_data = temp.path().join("linked-data");
        fs::create_dir_all(&linked_data)?;
        symlink(&outside, linked_data.join(".neruvik"))?;
        keep_log(
            &b"from the server\n"[..],
            &log_path(&linked_data, "rust-analyzer"),
        );
        assert!(!outside.join("logs").exists());
        Ok(())
    }

    /// What a server wrote to stderr just before it ended is in its log once it was
    /// stopped, also when writing the log is slow.
    #[cfg(unix)]
    #[test]
    fn stopping_a_server_waits_for_the_end_of_its_log() -> io::Result<()> {
        let _serial = one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let script = root.join("crashing.sh");
        fs::write(&script, "#!/bin/sh\necho last words >&2\nexit 1\n")?;
        let command = vec!["/bin/sh".into(), script.display().to_string()];
        // A slow disk: the log cannot be written for longer than stopping takes without
        // waiting for it (EXIT_GRACE and the signals), but less than STOP_WAIT more.
        let (locked, is_locked) = mpsc::channel();
        let slow = thread::spawn(move || {
            let _writing = LOG_WRITING.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = locked.send(());
            thread::sleep(Duration::from_millis(450));
        });
        is_locked.recv().expect("the log lock");
        let client = Client::start(root, "crashing", &command, egui::Context::default())?;
        assert!(wait_for(|| client.exited()));
        stop_all([client]);
        slow.join().expect("slow disk");
        assert_eq!(
            fs::read_to_string(log_path(root, "crashing"))?,
            "last words\n"
        );
        Ok(())
    }

    #[test]
    fn a_log_that_cannot_move_aside_stops_growing() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("logs/lsp-x.log");
        let full = vec![b'a'; usize::try_from(LOG_LIMIT).unwrap_or(usize::MAX)];
        keep_log(&full[..], &path);
        fs::create_dir(path.with_extension("log.1"))?;
        keep_log(&vec![b'b'; 100_000][..], &path);
        assert_eq!(fs::metadata(&path)?.len(), LOG_LIMIT);
        Ok(())
    }

    #[test]
    fn waiting_for_a_reply_ends_at_its_deadline_while_the_server_keeps_talking() {
        let (sender, messages) = mpsc::channel();
        thread::spawn(
            move || {
                while sender.send(json!({"method": "window/logMessage"})).is_ok() {}
            },
        );
        let (done, waited) = mpsc::channel();
        // On its own thread, so a wait that never ends fails the test instead of hanging.
        thread::spawn(move || {
            wait_for_reply(&messages, "x", Instant::now() + Duration::from_millis(50));
            let _ = done.send(());
        });
        assert!(
            waited.recv_timeout(Duration::from_secs(5)).is_ok(),
            "the wait outlived its deadline"
        );
    }

    #[test]
    fn a_full_log_moves_aside_and_keeps_the_newest_output() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("logs/lsp-x.log");
        let old = vec![b'a'; usize::try_from(LOG_LIMIT).unwrap_or(usize::MAX)];
        let mut stderr = old.clone();
        stderr.extend_from_slice(b"newest\n");
        keep_log(&stderr[..], &path);
        assert_eq!(fs::read_to_string(&path)?, "newest\n");
        assert_eq!(fs::read(path.with_extension("log.1"))?, old);
        Ok(())
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn server_cases() -> [(&'static str, &'static str, &'static str); 4] {
        [
            (
                "rust",
                "src/lib.rs",
                "pub fn neruvik_value() -> i32 { 42 }\npub fn call() -> i32 { neruvik_value() }\n",
            ),
            (
                "php",
                "src/Test.php",
                "<?php\nclass Test {\n    public function neruvik_value(): int { return 42; }\n    public function call_value(): int { return $this->neruvik_value(); }\n}\n",
            ),
            (
                "typescript",
                "src/main.ts",
                "function neruvik_value(): number { return 42; }\nexport function call(): number { return neruvik_value(); }\n",
            ),
            (
                "go",
                "src/main.go",
                "package sample\nfunc neruvik_value() int { return 42 }\nfunc call() int { return neruvik_value() }\n",
            ),
        ]
    }

    #[test]
    #[ignore = "requires installed language servers; run explicitly"]
    fn real_servers_complete_and_resolve_references() {
        let cases = server_cases();
        let filter = std::env::var("NERUVIK_TEST_LSP").unwrap_or_else(|_| "rust".into());
        for (lang, file, text) in cases {
            if !filter.split(',').any(|entry| entry == lang) {
                continue;
            }
            let temp = tempfile::tempdir().unwrap();
            let root = dunce::canonicalize(temp.path()).unwrap();
            fs::create_dir(root.join("src")).unwrap();
            fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"neruvik-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            )
            .unwrap();
            fs::write(
                root.join("go.mod"),
                "module example.com/neruvikfixture\n\ngo 1.22\n",
            )
            .unwrap();
            fs::write(root.join("tsconfig.json"), "{\"include\":[\"src\"]}").unwrap();
            let path = root.join(file);
            fs::write(&path, text).unwrap();
            let (_, default) = server(&path).unwrap();
            let command: Vec<String> = default.iter().map(|arg| (*arg).into()).collect();
            let mut client =
                Client::start(&root, "live", &command, egui::Context::default()).unwrap();
            let initialization = receive(&mut client, 0);
            let sync = &initialization["result"]["capabilities"]["textDocumentSync"];
            client.sync_kind = sync
                .as_u64()
                .or_else(|| sync["change"].as_u64())
                .unwrap_or(1);
            client
                .send(json!({"method":"initialized","params":{}}))
                .unwrap();
            let uri = client.sync(&path, lang, text).unwrap();
            let declaration = text.find("neruvik_value").unwrap();
            let mut references = false;
            let mut completions = false;
            for attempt in 0..18 {
                let one = 1 + attempt * 2;
                let two = one + 1;
                let pos = position(text, declaration + 3);
                client.send(json!({"id":one,"method":"textDocument/references","params":{"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character},"context":{"includeDeclaration":false}}})).unwrap();
                let result = receive(&mut client, one);
                references |= result["result"].as_array().is_some_and(|locations| {
                    locations
                        .iter()
                        .any(|location| location["uri"] == json!(uri))
                });
                let call = text.rfind("neruvik_value").unwrap();
                let pos = position(text, call + 4);
                client.send(json!({"id":two,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character}}})).unwrap();
                let result = receive(&mut client, two);
                completions |= result["result"]
                    .as_array()
                    .or_else(|| result["result"]["items"].as_array())
                    .is_some_and(|items| {
                        items.iter().any(|item| {
                            item["label"]
                                .as_str()
                                .is_some_and(|label| label.starts_with("neruvik_value"))
                        })
                    });
                if references && completions {
                    break;
                }
                std::thread::sleep(Duration::from_millis(450));
            }
            assert!(
                references && completions,
                "{lang}: references={references}, completions={completions}"
            );
            eprintln!("{lang}: references and completions passed");
            let pos = position(text, declaration + 3);
            let mut callers = Vec::new();
            for attempt in 0..10 {
                let prepare = 100 + attempt * 2;
                client.send(json!({"id":prepare,"method":"textDocument/prepareCallHierarchy","params":{"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character}}})).unwrap();
                let items = receive(&mut client, prepare)["result"].clone();
                if let Some(item) = items.as_array().and_then(|items| items.first()) {
                    client.send(json!({"id":prepare + 1,"method":"callHierarchy/incomingCalls","params":{"item":item}})).unwrap();
                    callers = receive(&mut client, prepare + 1)["result"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|call| call["from"]["name"].as_str().map(str::to_owned))
                        .collect();
                    if !callers.is_empty() {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(450));
            }
            if matches!(lang, "rust" | "go") {
                assert!(
                    callers.iter().any(|name| name.starts_with("call")),
                    "{lang}: callers={callers:?}"
                );
            }
            eprintln!("{lang}: call hierarchy callers {callers:?}");
        }
    }

    #[test]
    #[ignore = "requires vscode-langservers-extracted"]
    fn html_and_css_complete_markup_and_properties() {
        for (file, before, after, label) in [
            ("index.html", "<di", "", "div"),
            ("style.css", "body { col", "}", "color"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let root = dunce::canonicalize(temp.path()).unwrap();
            let path = root.join(file);
            let text = format!("{before}{after}");
            fs::write(&path, &text).unwrap();
            let (lang, default) = server(&path).unwrap();
            let command: Vec<String> = default.iter().map(|arg| (*arg).into()).collect();
            let mut client =
                Client::start(&root, "live", &command, egui::Context::default()).unwrap();
            assert!(receive(&mut client, 0).get("result").is_some());
            client
                .send(json!({"method":"initialized","params":{}}))
                .unwrap();
            let uri = client.sync(&path, lang, &text).unwrap();
            client.send(json!({"id":1,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":0,"character":before.len()}}})).unwrap();
            let result = receive(&mut client, 1);
            let items = result["result"]
                .as_array()
                .or_else(|| result["result"]["items"].as_array())
                .unwrap();
            assert!(
                items.iter().any(|item| item["label"] == label),
                "{lang}: {result}"
            );
            eprintln!("{lang}: completions passed");
        }
    }

    fn receive(client: &mut Client, id: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let response = client
                .messages
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if response["id"] == json!(id) && response.get("method").is_none() {
                return response;
            }
            if let Some(id) = response
                .get("id")
                .filter(|_| response.get("method").is_some())
            {
                let result = if let Some(items) = response["params"]["items"].as_array() {
                    json!(vec![Value::Null; items.len()])
                } else {
                    Value::Null
                };
                client.send(json!({"id":id,"result":result})).unwrap();
            }
        }
    }
}
