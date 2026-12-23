//! Code suggested while typing: gray text after the caret that Tab accepts.
//!
//! The suggestions come from the person's Claude subscription through the `claude` CLI,
//! with the model chosen in the preferences (Haiku by default).
//! A new process per suggestion takes seconds to start, so one process stays open and
//! every request is a new turn of its session. Two processes start as soon as a project
//! is open, each with a first turn that warms it up, so even the first suggestion is
//! quick, and a request goes to a free one while an answer made useless by an edit still
//! finishes in the other. (Interrupting that answer instead was measured slower: the
//! turn after an interrupt takes longer.) The first lines of an answer show while the
//! rest is written, and a suggestion the person types along with stays on screen without
//! a new request. After `TURNS` turns a session is replaced by a fresh one: every turn
//! carries the whole history, so short sessions keep each turn light on the plan's
//! limits. The process gets no tools,
//! MCP servers, settings or skills: only the excerpt around the caret goes in.

use crate::{usage, workspace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The pause in typing after which a suggestion is asked for.
pub const DELAY: Duration = Duration::from_millis(300);
/// The shorter pause after a character that more code nearly always follows.
const QUICK_DELAY: Duration = Duration::from_millis(150);
/// The characters, ending the text before the caret, that earn the shorter pause.
const QUICK_AFTER: [char; 9] = ['.', '(', '[', '{', ',', ':', '=', '>', '\n'];
/// Characters before and after the caret sent with a request.
const BEFORE: usize = 3_000;
const AFTER: usize = 1_000;
/// Lines of a suggestion shown at most.
const MAX_LINES: usize = 8;
/// Turns, the warm-up included, after which a session gives way to a fresh one.
const TURNS: u32 = 8;
/// Sessions kept warm.
const POOL: usize = 2;
/// The longest a turn may take: a session stuck longer is replaced, and one that cannot
/// even finish its warm-up stops suggestions.
const TURN_LIMIT: Duration = Duration::from_secs(30);
/// How long a closed session waits for the rest of its stderr.
const STDERR_GRACE: Duration = Duration::from_millis(200);
/// Characters of the CLI's error output kept to explain why it closed.
const STDERR_TAIL: usize = 500;
const NOTHING: &str = "<none>";
const CURSOR: &str = "<CURSOR>";
/// The first turn of every session, answered while nobody waits.
const WARM_UP: &str = "<file path=\"warm-up.rs\">\nfn main() {\n    <CURSOR>\n}\n</file>";

const SYSTEM: &str = "You are a code completion engine inside an editor. Each message \
holds an excerpt of a file with a <CURSOR> marker. Reply with exactly the text to insert \
at <CURSOR>: no explanation, no code fences, no text that is already before or after the \
marker. Finish the current statement or block in the file's style, at most 8 lines. \
If nothing fits, reply <none>.";

/// The model that suggests, chosen in the editor preferences.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    /// The fastest, and the lightest on the plan's limits.
    #[default]
    Haiku,
    Sonnet,
    Opus,
}

impl Model {
    pub const ALL: [Self; 3] = [Self::Haiku, Self::Sonnet, Self::Opus];

    /// The alias the `claude` CLI takes for `--model`.
    fn cli(self) -> &'static str {
        match self {
            Self::Haiku => "haiku",
            Self::Sonnet => "sonnet",
            Self::Opus => "opus",
        }
    }

    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Haiku => t!("prefs.suggestion_model.haiku"),
            Self::Sonnet => t!("prefs.suggestion_model.sonnet"),
            Self::Opus => t!("prefs.suggestion_model.opus"),
        }
    }
}

/// Where a suggestion applies: a document's text and caret when it was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    path: PathBuf,
    cursor: usize,
    text: u64,
}

impl Key {
    pub fn new(path: &Path, text: &str, cursor: usize) -> Self {
        let mut hasher = std::hash::DefaultHasher::new();
        text.hash(&mut hasher);
        Self {
            path: path.to_path_buf(),
            cursor,
            text: hasher.finish(),
        }
    }
}

/// A suggestion on screen, and how much of it the person typed since it arrived.
#[derive(Debug)]
pub struct Ghost {
    /// The request it answers.
    origin: Key,
    /// The text and caret it shows at now.
    at: Key,
    text: String,
    /// Bytes at the start of `text` that the person typed.
    typed: usize,
}

impl Ghost {
    fn new(origin: &Key, text: String) -> Self {
        Self {
            origin: origin.clone(),
            at: origin.clone(),
            text,
            typed: 0,
        }
    }

    /// The part still to insert.
    fn rest(&self) -> &str {
        &self.text[self.typed..]
    }

    /// The suggestion after an edit that typed its start, given the text and caret after
    /// the edit; none when the edit was anything else or typed all of it.
    fn typed_through(mut self, path: &Path, text: &str, cursor: usize) -> Option<Self> {
        let from = self.at.cursor;
        if self.at.path != path || cursor <= from {
            return None;
        }
        let start = byte_at(text, from);
        let end = start + byte_at(&text[start..], cursor - from);
        let inserted = &text[start..end];
        if !self.rest().starts_with(inserted) {
            return None;
        }
        let before = [&text[..start], &text[end..]].concat();
        if Key::new(path, &before, from) != self.at {
            return None;
        }
        self.typed += inserted.len();
        self.at = Key::new(path, text, cursor);
        (self.typed < self.text.len()).then_some(self)
    }

    /// More of the same answer arrived: kept while it still starts with what was typed.
    fn grow(&mut self, text: String) -> bool {
        let fits = text.len() > self.typed && text.starts_with(&self.text[..self.typed]);
        if fits {
            self.text = text;
        }
        fits
    }
}

/// What a finished turn brings to the application.
#[derive(Debug)]
pub enum Event {
    /// A turn's tokens and cost, for the usage of the project the session ran in.
    Used(PathBuf, usage::Usage),
    /// The CLI cannot answer: suggestions stop until they are turned on again.
    Failed(String),
}

/// A suggestion asked for, with what cleaning its answer needs.
#[derive(Debug, PartialEq)]
struct Request {
    key: Key,
    message: String,
    /// The current line up to the caret, and the lines after the caret.
    line: String,
    after: String,
}

/// The suggestions of the application.
pub struct Suggest {
    /// Warm sessions, at most `POOL`: a request goes to a free one while an older
    /// request, made useless by an edit, finishes in another.
    sessions: Vec<Session>,
    /// The newest request, waiting for a free session.
    queued: Option<Request>,
    ghost: Option<Ghost>,
    /// An edit happened and no suggestion was asked for since.
    pub wanted: bool,
    pub last_edit: Instant,
    /// The pause after the last edit before asking.
    pub delay: Duration,
    /// Why the CLI failed; nothing is asked until suggestions are turned on again.
    failed: Option<String>,
    reported: bool,
    /// The model the processes run; another one starts them again.
    model: Model,
    /// A suggestion was just inserted: the edit that follows is that insertion.
    accepted: bool,
    /// Repainted when a reply arrives, so it shows without polling.
    context: Option<egui::Context>,
}

impl Default for Suggest {
    fn default() -> Self {
        Self {
            sessions: Vec::new(),
            queued: None,
            ghost: None,
            wanted: false,
            last_edit: Instant::now(),
            delay: DELAY,
            failed: None,
            reported: false,
            model: Model::default(),
            accepted: false,
            context: None,
        }
    }
}

impl Suggest {
    /// The text changed to `text` with the caret at `cursor`. A suggestion the edit typed
    /// the start of stays with the rest; otherwise it goes, the running request is
    /// dropped, and a new one is due after a pause.
    pub fn edited(&mut self, ghost: Option<Ghost>, path: &Path, text: &str, cursor: usize) {
        self.queued = None;
        self.ghost = ghost.and_then(|ghost| ghost.typed_through(path, text, cursor));
        if self.ghost.is_some() {
            self.wanted = false;
            return;
        }
        self.drop_asked();
        self.wanted = true;
        self.last_edit = Instant::now();
        self.delay = if quick(text, cursor) {
            QUICK_DELAY
        } else {
            DELAY
        };
    }

    /// Take the suggestion on screen, to see whether an edit typed along with it.
    pub fn take_ghost(&mut self) -> Option<Ghost> {
        self.ghost.take()
    }

    /// The caret moved or the person dismissed the suggestion.
    pub fn dismiss(&mut self) {
        self.ghost = None;
        self.queued = None;
        self.wanted = false;
        self.drop_asked();
    }

    /// Stop the processes and forget a failure, as when suggestions are turned off.
    pub fn stop(&mut self) {
        *self = Self {
            context: self.context.take(),
            ..Self::default()
        };
    }

    /// Wakes the UI when the earliest running turn passes [`TURN_LIMIT`], so a
    /// turn that never ends is noticed even without input.
    fn watch(&self, ctx: &egui::Context) {
        let left = self
            .sessions
            .iter()
            .filter(|session| !matches!(session.turn, Turn::Idle))
            .map(|session| TURN_LIMIT.saturating_sub(session.since.elapsed()))
            .min();
        if let Some(left) = left {
            ctx.request_repaint_after(left + Duration::from_millis(10));
        }
    }

    pub fn busy(&self) -> bool {
        self.queued.is_some()
            || self
                .sessions
                .iter()
                .any(|session| matches!(session.turn, Turn::Asked(_)))
    }

    pub fn failed(&self) -> bool {
        self.failed.is_some()
    }

    /// Whether a suggestion waits to be shown, before hashing a text to find out where.
    pub fn has_ghost(&self) -> bool {
        self.ghost.is_some()
    }

    /// The suggestion for this text and caret, if one arrived for exactly them.
    pub fn ghost(&self, key: &Key) -> Option<&str> {
        self.ghost
            .as_ref()
            .filter(|ghost| ghost.at == *key)
            .map(Ghost::rest)
    }

    /// Take the suggestion to insert it.
    pub fn accept(&mut self, key: &Key) -> Option<String> {
        let text = self
            .ghost
            .take_if(|ghost| ghost.at == *key)
            .map(|ghost| ghost.rest().to_owned());
        self.accepted = text.is_some();
        text
    }

    /// Whether the last edit inserted a suggestion; asking clears it.
    pub fn take_accepted(&mut self) -> bool {
        std::mem::take(&mut self.accepted)
    }

    /// Send the queued request, once the usage of the finished turns is recorded and the
    /// project is still within its budget.
    pub fn dispatch(&mut self) {
        self.send();
    }

    /// Drop the queued request, as when the project reached its budget.
    pub fn hold(&mut self) {
        self.queued = None;
    }

    /// Wake the application through `context` when a reply arrives.
    pub fn attach(&mut self, context: &egui::Context) {
        if self.context.is_none() {
            self.context = Some(context.clone());
        }
    }

    /// Keep `POOL` sessions for `root` running, so they are warm when a request comes.
    pub fn warm(&mut self, model: Model, root: &Path) {
        if self.failed.is_some() {
            return;
        }
        if self.model != model || self.sessions.iter().any(|session| session.root != root) {
            self.sessions.clear();
        }
        self.model = model;
        while self.sessions.len() < POOL {
            match Session::start(root, model, self.context.clone()) {
                Ok(session) => self.sessions.push(session),
                Err(error) => return self.fail(error),
            }
        }
    }

    /// Ask for a suggestion at the caret; only the newest request matters.
    pub fn ask(&mut self, model: Model, root: &Path, path: &Path, text: &str, cursor: usize) {
        if self.failed.is_some() {
            return;
        }
        let Some(request) = request(path, text, cursor) else {
            return;
        };
        self.warm(model, root);
        if self.failed.is_some() {
            return;
        }
        self.drop_asked();
        self.queued = Some(request);
        self.send();
    }

    /// The request being answered is for an older text: its answer will be ignored.
    fn drop_asked(&mut self) {
        for session in &mut self.sessions {
            if matches!(session.turn, Turn::Asked(_)) {
                session.turn = Turn::Stale;
            }
        }
    }

    /// Send the queued request to a free session.
    fn send(&mut self) {
        if self.queued.is_none() {
            return;
        }
        let Some(session) = self
            .sessions
            .iter_mut()
            .find(|session| matches!(session.turn, Turn::Idle))
        else {
            return;
        };
        let Some(request) = self.queued.take() else {
            return;
        };
        if let Err(error) = session.send(&request.message) {
            return self.fail(error);
        }
        session.turn = Turn::Asked(request);
    }

    fn fail(&mut self, error: String) {
        let reported = self.reported;
        self.stop();
        self.failed = Some(error);
        self.reported = reported;
    }

    /// Take the sessions' replies and return what the application has to handle; the
    /// newest request waits for `dispatch`. Worn and stuck sessions go, and `warm`
    /// replaces them.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        for index in 0..self.sessions.len() {
            for reply in self.sessions[index].replies() {
                let session = &mut self.sessions[index];
                match reply {
                    Reply::Partial(text) => {
                        if let Turn::Asked(asked) = &session.turn
                            && self.queued.is_none()
                        {
                            show(&mut self.ghost, asked, &text);
                        }
                    }
                    Reply::Answer { text, usage } => {
                        let used = charge(&mut session.cost, usage);
                        events.push(Event::Used(session.root.clone(), used));
                        let turn = std::mem::replace(&mut session.turn, Turn::Idle);
                        if let Turn::Asked(asked) = turn
                            && self.queued.is_none()
                        {
                            show(&mut self.ghost, &asked, &text);
                        }
                    }
                    Reply::Error(error) | Reply::Ended(error) => {
                        self.fail(error);
                        break;
                    }
                }
            }
            if self.failed.is_some() {
                break;
            }
        }
        if self.sessions.iter().any(|session| {
            matches!(session.turn, Turn::WarmingUp) && session.since.elapsed() > TURN_LIMIT
        }) {
            self.fail(t!("editor.suggest.timeout", seconds = TURN_LIMIT.as_secs()).into_owned());
        }
        self.sessions.retain(|session| match session.turn {
            Turn::Idle => session.turns < TURNS,
            _ => session.since.elapsed() <= TURN_LIMIT,
        });
        if let Some(error) = self.failed.as_ref().filter(|_| !self.reported) {
            self.reported = true;
            let error = if error.is_empty() {
                t!("editor.suggest.ended").into_owned()
            } else {
                error.clone()
            };
            events.push(Event::Failed(error));
        }
        events
    }
}

/// Show `answer` to `asked`, the whole of it or its first lines: as a new suggestion, or
/// as more of the one already on screen.
fn show(ghost: &mut Option<Ghost>, asked: &Request, answer: &str) {
    let Some(text) = clean(answer, &asked.line, &asked.after) else {
        return;
    };
    match ghost {
        Some(shown) if shown.origin == asked.key => {
            if !shown.grow(text) {
                *ghost = None;
            }
        }
        _ => *ghost = Some(Ghost::new(&asked.key, text)),
    }
}

impl crate::App {
    /// Warm the session, take the answers, and ask for a suggestion once typing paused.
    pub(super) fn poll_suggest(&mut self, ctx: &egui::Context) {
        let Some(workspace) = self
            .workspace
            .as_ref()
            .filter(|_| self.preferences.suggestions)
        else {
            self.suggest.stop();
            return;
        };
        let root = workspace.root().to_path_buf();
        let budget = workspace.settings.agent_budget;
        self.suggest.attach(ctx);
        for event in self.suggest.poll() {
            match event {
                Event::Used(ran_in, run) => match usage::record(&ran_in, &run) {
                    // A session of the previous project may finish after a switch.
                    Ok(total) if ran_in == root => self.usage_today = total,
                    Ok(_) => {}
                    Err(error) => {
                        self.status =
                            t!("app.status.usage_save_failed", error = error).into_owned();
                    }
                },
                Event::Failed(error) => {
                    self.status = t!("editor.suggest.failed", error = error).into_owned();
                }
            }
        }
        self.suggest.watch(ctx);
        let over = usage::over_budget(&self.usage_today, budget).is_some();
        // Only for the file editor on screen, with no list over it.
        let covered = !self.editor_shown()
            || self
                .editor_view()
                .is_some_and(|view| !view.completion.items.is_empty());
        if over || covered {
            self.suggest.hold();
        } else {
            self.suggest.dispatch();
        }
        if over {
            return;
        }
        let model = self.preferences.suggestion_model;
        self.suggest.warm(model, &root);
        self.suggest.watch(ctx);
        if !self.suggest.wanted {
            return;
        }
        let idle = self.suggest.last_edit.elapsed();
        if idle < self.suggest.delay {
            ctx.request_repaint_after(self.suggest.delay.saturating_sub(idle));
            return;
        }
        self.suggest.wanted = false;
        let Some(tab) = self.active.map(|index| &self.tabs[index]) else {
            return;
        };
        if tab.view.carets.is_multi() || tab.external() || covered {
            return;
        }
        self.suggest
            .ask(model, &root, &tab.relative, &tab.text, tab.view.cursor);
    }
}

/// What the reader thread passes on.
#[derive(Debug, PartialEq)]
enum Reply {
    /// The complete lines of the answer so far.
    Partial(String),
    Answer {
        text: String,
        usage: Option<usage::Usage>,
    },
    Error(String),
    /// The process closed its output, with the end of its error output, if any.
    Ended(String),
}

/// What a session's current turn is for.
enum Turn {
    Idle,
    /// The first turn, whose answer nobody waits for.
    WarmingUp,
    Asked(Request),
    /// A turn whose answer an edit made useless.
    Stale,
}

/// One `claude` process and the turns it answered.
struct Session {
    root: PathBuf,
    /// Taken by `drop`, which waits for the process off the UI thread.
    child: Option<Child>,
    stdin: ChildStdin,
    replies: Receiver<Reply>,
    turn: Turn,
    /// When the current turn was sent.
    since: Instant,
    turns: u32,
    /// The CLI reports the session's cost so far; a turn costs the difference.
    cost: f64,
}

impl Session {
    /// Start the process and its warm-up turn.
    fn start(root: &Path, model: Model, context: Option<egui::Context>) -> Result<Self, String> {
        if workspace::locate("claude").is_none() {
            return Err(t!("editor.suggest.missing").into_owned());
        }
        let mut command = workspace::tool("claude");
        command
            .args(arguments(model))
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err(t!("editor.suggest.ended").into_owned());
        };
        // The CLI explains a rejected launch only there. The tail is shared, so a
        // helper process that keeps stderr open cannot hold back the report.
        let tail = Arc::new(Mutex::new(String::new()));
        let errors = std::thread::spawn({
            let tail = Arc::clone(&tail);
            move || {
                let mut stderr = stderr;
                let mut chunk = [0; 512];
                while let Ok(read @ 1..) = stderr.read(&mut chunk) {
                    let Ok(mut tail) = tail.lock() else {
                        return;
                    };
                    tail.push_str(&String::from_utf8_lossy(&chunk[..read]));
                    if let Some((cut, _)) = tail.char_indices().rev().nth(STDERR_TAIL) {
                        tail.drain(..cut);
                    }
                }
            }
        });
        let (sender, replies) = channel();
        std::thread::spawn(move || {
            let wake = || {
                if let Some(context) = &context {
                    context.request_repaint();
                }
            };
            let mut reader = Reader::default();
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Some(reply) = reader.read(&line) else {
                    continue;
                };
                if sender.send(reply).is_err() {
                    return;
                }
                wake();
            }
            let deadline = Instant::now() + STDERR_GRACE;
            while !errors.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let reason = tail.lock().map_or_else(
                |_| String::new(),
                |tail| tail.split_whitespace().collect::<Vec<_>>().join(" "),
            );
            let _ = sender.send(Reply::Ended(reason));
            wake();
        });
        let mut session = Self {
            root: root.to_path_buf(),
            child: Some(child),
            stdin,
            replies,
            turn: Turn::Idle,
            since: Instant::now(),
            turns: 0,
            cost: 0.0,
        };
        session.send(WARM_UP)?;
        session.turn = Turn::WarmingUp;
        Ok(session)
    }

    fn send(&mut self, message: &str) -> Result<(), String> {
        let line = json!({"type": "user", "message": {"role": "user", "content": message}});
        writeln!(self.stdin, "{line}")
            .and_then(|()| self.stdin.flush())
            .map_err(|error| error.to_string())?;
        self.turns += 1;
        self.since = Instant::now();
        Ok(())
    }

    /// The replies that arrived since the last call.
    fn replies(&mut self) -> Vec<Reply> {
        let mut replies = Vec::new();
        loop {
            match self.replies.try_recv() {
                Ok(reply) => replies.push(reply),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    replies.push(Reply::Ended(String::new()));
                    break;
                }
            }
        }
        replies
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            std::thread::spawn(move || child.wait());
        }
    }
}

/// Turns the CLI's output lines into replies, gathering the streamed text of a turn.
#[derive(Default)]
struct Reader {
    text: String,
}

impl Reader {
    fn read(&mut self, line: &str) -> Option<Reply> {
        let event: Value = serde_json::from_str(line).ok()?;
        if let Some(delta) = delta(&event) {
            self.text.push_str(delta);
            // Only whole lines show: a half-written one would flicker.
            let complete = self.text.rfind('\n').filter(|_| delta.contains('\n'))?;
            return Some(Reply::Partial(self.text[..complete].to_owned()));
        }
        let reply = reply(&event)?;
        self.text.clear();
        Some(reply)
    }
}

/// The text a streamed event adds to the answer.
fn delta(event: &Value) -> Option<&str> {
    if event["type"] != "stream_event" || event["event"]["type"] != "content_block_delta" {
        return None;
    }
    event["event"]["delta"]["text"].as_str()
}

/// A turn's own usage: the CLI reports the session's cost so far, `seen` holds the total
/// already charged.
fn charge(seen: &mut f64, usage: Option<usage::Usage>) -> usage::Usage {
    let mut usage = usage.unwrap_or_default();
    let total = usage.cost;
    usage.cost = (total - *seen).max(0.0);
    *seen = seen.max(total);
    usage
}

fn arguments(model: Model) -> Vec<&'static str> {
    vec![
        "-p",
        "--model",
        model.cli(),
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--setting-sources",
        "",
        "--no-session-persistence",
        "--system-prompt",
        SYSTEM,
    ]
}

/// A turn's answer from Claude Code's `result` event; an error result ends the session.
fn reply(event: &Value) -> Option<Reply> {
    if event["type"] != "result" {
        return None;
    }
    let text = event["result"].as_str().unwrap_or_default().to_owned();
    if event["is_error"].as_bool() == Some(true) {
        return Some(Reply::Error(text));
    }
    Some(Reply::Answer {
        text,
        usage: usage::from_event(event),
    })
}

/// The byte where character `chars` of `text` starts.
fn byte_at(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(byte, _)| byte)
}

/// Whether the text before the caret ends with a character more code nearly always
/// follows, which earns the shorter pause.
fn quick(text: &str, cursor: usize) -> bool {
    text[..byte_at(text, cursor)]
        .trim_end_matches([' ', '\t'])
        .ends_with(QUICK_AFTER)
}

/// The request for a suggestion at `cursor` (in characters), or none when the caret is
/// not at the end of its line: a suggestion inside a line would cover its rest.
fn request(path: &Path, text: &str, cursor: usize) -> Option<Request> {
    let (before, after) = text.split_at(byte_at(text, cursor));
    let rest = after.split('\n').next().unwrap_or_default();
    if !rest.trim().is_empty() {
        return None;
    }
    let line = before.rsplit('\n').next().unwrap_or_default();
    // A suggestion on an empty line after an empty line is mostly noise.
    if line.trim().is_empty()
        && before
            .strip_suffix(line)
            .is_some_and(|earlier| earlier.trim_end_matches([' ', '\t']).ends_with("\n\n"))
    {
        return None;
    }
    let start = before
        .char_indices()
        .rev()
        .nth(BEFORE.saturating_sub(1))
        .map_or(0, |(byte, _)| byte);
    let end = after
        .char_indices()
        .nth(AFTER)
        .map_or(after.len(), |(byte, _)| byte);
    let message = format!(
        "<file path=\"{}\">\n{}{CURSOR}{}\n</file>",
        path.display(),
        &before[start..],
        &after[..end],
    );
    Some(Request {
        key: Key::new(path, text, cursor),
        message,
        line: line.to_owned(),
        // Only the lines near the caret matter to `clean`.
        after: after[..end].to_owned(),
    })
}

/// The text to show from the model's answer, or none when there is nothing to add.
fn clean(answer: &str, line: &str, after: &str) -> Option<String> {
    // Only an answer wrapped in a fence is unwrapped: backticks may be the code itself.
    let fenced = answer
        .trim_start()
        .strip_prefix("```")
        .and_then(|rest| rest.split_once('\n'))
        .is_some_and(|(tag, _)| {
            tag.trim()
                .chars()
                .all(|c| c.is_alphanumeric() || "+-_#.".contains(c))
        });
    let mut text = if fenced {
        crate::inline_agent::code(answer)
    } else {
        answer.trim_matches('\n').to_owned()
    };
    if text.trim() == NOTHING || text.trim().is_empty() {
        return None;
    }
    // The answer may repeat the line up to the caret: the whole of it with its
    // indentation, or the code typed so far without it.
    let repeated = text.strip_prefix(line).or_else(|| {
        let typed = line.trim_start();
        (!typed.is_empty())
            .then(|| text.strip_prefix(typed))
            .flatten()
    });
    if let Some(rest) = repeated {
        text = rest.to_owned();
    }
    let mut lines: Vec<&str> = text.lines().map(str::trim_end).take(MAX_LINES).collect();
    // Lines that are already in the file after the caret are not suggested again.
    let following: Vec<&str> = after
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    while lines.len() > 1
        && lines.last().is_some_and(|last| {
            following
                .iter()
                .take(lines.len())
                .any(|f| *f == last.trim())
        })
    {
        lines.pop();
    }
    while lines.last().is_some_and(|last| last.trim().is_empty()) {
        lines.pop();
    }
    let text = lines.join("\n");
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_model_reaches_the_cli_and_the_preferences_file() {
        let args = arguments(Model::Sonnet);
        let at = args.iter().position(|arg| *arg == "--model").unwrap();
        assert_eq!(args[at + 1], "sonnet");
        assert_eq!(serde_json::to_string(&Model::Opus).unwrap(), "\"opus\"");
        let stored: crate::preferences::Preferences =
            serde_json::from_str(r#"{"suggestion_model": "sonnet"}"#).unwrap();
        assert_eq!(stored.suggestion_model, Model::Sonnet);
        let fresh: crate::preferences::Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(fresh.suggestion_model, Model::Haiku);
    }

    #[test]
    fn asks_only_at_the_end_of_a_line() {
        let path = Path::new("src/a.rs");
        let text = "fn add(a: i32) -> i32 {\n    a\n}\n";
        assert!(request(path, text, 23).is_some(), "after the brace");
        assert!(request(path, text, 10).is_none(), "inside the signature");
    }

    #[test]
    fn marks_the_caret_in_the_excerpt() {
        let text = "let v = items.iter().\nnext();";
        let request = request(Path::new("a.rs"), text, 21).unwrap();
        assert!(request.message.contains("items.iter().<CURSOR>\nnext();"));
        assert_eq!(request.line, "let v = items.iter().");
    }

    #[test]
    fn counts_the_caret_in_characters() {
        let text = "// zażółć\nlet ";
        let cursor = text.chars().count();
        let request = request(Path::new("a.rs"), text, cursor).unwrap();
        assert!(request.message.contains("let <CURSOR>"));
    }

    #[test]
    fn skips_a_second_empty_line() {
        let text = "fn a() {}\n\n";
        assert!(request(Path::new("a.rs"), text, text.chars().count()).is_none());
    }

    #[test]
    fn clean_drops_nothing_and_fences() {
        assert_eq!(clean("<none>", "let x", ""), None);
        assert_eq!(
            clean("```\";", "let fence = \"", ""),
            Some("```\";".into()),
            "backticks in the code"
        );
        assert_eq!(
            clean("```rust\na + b\n```", "    ", ""),
            Some("a + b".into())
        );
    }

    #[test]
    fn clean_drops_text_already_typed() {
        assert_eq!(
            clean("let v = items.iter().map(f);", "let v = items.iter().", ""),
            Some("map(f);".into())
        );
        assert_eq!(clean("    a + b", "    ", ""), Some("a + b".into()));
        assert_eq!(
            clean("    items.len()", "    i", ""),
            Some("tems.len()".into()),
            "the whole line repeated with its indent"
        );
        assert_eq!(
            clean("    a + b", "", ""),
            Some("    a + b".into()),
            "keeps the indent"
        );
    }

    #[test]
    fn clean_drops_lines_that_follow_the_caret() {
        assert_eq!(
            clean("remove(&path)?;\n}", "    std::fs::", "\n}\n"),
            Some("remove(&path)?;".into())
        );
    }

    #[test]
    fn clean_keeps_at_most_eight_lines() {
        let answer = (0..12)
            .map(|n| format!("a{n};"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            clean(&answer, "    ", "").unwrap().lines().count(),
            MAX_LINES
        );
    }

    #[test]
    fn a_turn_costs_the_difference_of_the_running_total() {
        let mut seen = 0.0;
        let turn = |cost| usage::Usage {
            cost,
            runs: 1,
            ..usage::Usage::default()
        };
        assert!((charge(&mut seen, Some(turn(0.01))).cost - 0.01).abs() < 1e-9);
        assert!((charge(&mut seen, Some(turn(0.015))).cost - 0.005).abs() < 1e-9);
    }

    #[test]
    fn an_error_result_ends_the_session() {
        let event = json!({"type": "result", "is_error": true, "result": "Not logged in"});
        assert!(matches!(reply(&event), Some(Reply::Error(text)) if text == "Not logged in"));
        let event = json!({"type": "result", "result": "a + b", "total_cost_usd": 0.01});
        assert!(matches!(reply(&event), Some(Reply::Answer { text, .. }) if text == "a + b"));
    }

    fn shown(path: &Path, text: &str, cursor: usize, answer: &str) -> Ghost {
        Ghost::new(&Key::new(path, text, cursor), answer.into())
    }

    #[test]
    fn typing_the_start_of_a_suggestion_keeps_the_rest() {
        let path = Path::new("a.rs");
        let ghost = shown(path, "let v = ", 8, "items.len();");
        let ghost = ghost.typed_through(path, "let v = it", 10).unwrap();
        assert_eq!(ghost.rest(), "ems.len();");
        let mut suggest = Suggest::default();
        suggest.edited(Some(ghost), path, "let v = ite", 11);
        assert!(!suggest.wanted, "no new request");
        let key = Key::new(path, "let v = ite", 11);
        assert_eq!(suggest.ghost(&key), Some("ms.len();"));
        assert_eq!(suggest.accept(&key).as_deref(), Some("ms.len();"));
    }

    #[test]
    fn other_edits_drop_the_suggestion() {
        let path = Path::new("a.rs");
        let typo = shown(path, "let v = ", 8, "items.len();");
        assert!(
            typo.typed_through(path, "let v = x", 9).is_none(),
            "another char"
        );
        let elsewhere = shown(path, "let v = ", 8, "items.len();");
        assert!(
            elsewhere.typed_through(path, "plet v = i", 10).is_none(),
            "an edit before the caret"
        );
        let whole = shown(path, "let v = ", 8, "it");
        assert!(
            whole.typed_through(path, "let v = it", 10).is_none(),
            "typed it all"
        );
        let mut suggest = Suggest::default();
        suggest.edited(None, path, "let v = x", 9);
        assert!(suggest.wanted);
    }

    #[test]
    fn the_rest_of_an_answer_extends_the_lines_shown() {
        let path = Path::new("a.rs");
        let asked = request(path, "fn a() {\n    ", 13).unwrap();
        let mut ghost = None;
        show(&mut ghost, &asked, "let a = 1;");
        let typed = ghost
            .take()
            .unwrap()
            .typed_through(path, "fn a() {\n    let", 16);
        ghost = typed;
        show(&mut ghost, &asked, "let a = 1;\n    let b = 2;");
        let key = Key::new(path, "fn a() {\n    let", 16);
        let mut suggest = Suggest {
            ghost,
            ..Suggest::default()
        };
        assert_eq!(
            suggest.accept(&key).as_deref(),
            Some(" a = 1;\n    let b = 2;")
        );
        show(&mut suggest.ghost, &asked, "let a = 1;");
        let mut ghost = suggest
            .ghost
            .take()
            .unwrap()
            .typed_through(path, "fn a() {\n    x", 14);
        assert!(ghost.is_none());
        ghost = Some(shown(path, "x", 1, "abc"));
        show(&mut ghost, &asked, "zzz");
        assert_eq!(
            ghost.unwrap().rest(),
            "zzz",
            "a new request replaces an old answer"
        );
    }

    #[test]
    fn the_reader_passes_on_whole_lines_as_they_stream() {
        let delta = |text: &str| {
            json!({"type": "stream_event", "event": {"type": "content_block_delta",
                "delta": {"type": "text_delta", "text": text}}})
            .to_string()
        };
        let mut reader = Reader::default();
        assert_eq!(reader.read(&delta("let a")), None, "half a line");
        assert_eq!(
            reader.read(&delta(" = 1;\n    let")),
            Some(Reply::Partial("let a = 1;".into()))
        );
        assert_eq!(reader.read(r#"{"type":"system"}"#), None);
        let result = json!({"type": "result", "result": "let a = 1;"}).to_string();
        assert!(matches!(reader.read(&result), Some(Reply::Answer { .. })));
        assert_eq!(reader.read(&delta("x")), None, "a new turn starts empty");
    }

    #[test]
    fn waits_less_after_characters_more_code_follows() {
        assert!(quick("items.", 6));
        assert!(quick("call(a, ", 8));
        assert!(quick("{\n    ", 6));
        assert!(!quick("let ite", 7));
        let mut suggest = Suggest::default();
        suggest.edited(None, Path::new("a.rs"), "items.", 6);
        assert_eq!(suggest.delay, QUICK_DELAY);
        suggest.edited(None, Path::new("a.rs"), "items.l", 7);
        assert_eq!(suggest.delay, DELAY);
    }

    /// Opt-in: drives the real `claude` CLI on the person's subscription (Haiku).
    #[test]
    #[ignore = "runs the claude CLI and uses the subscription; run with --ignored"]
    fn claude_suggests_and_keeps_its_session_warm() {
        let root = std::env::temp_dir();
        let path = Path::new("src/math.rs");
        let mut suggest = Suggest::default();
        let mut answers = Vec::new();
        for text in [
            "fn add(a: i32, b: i32) -> i32 {\n    ",
            "fn mul(a: i32, b: i32) -> i32 {\n    ",
        ] {
            let cursor = text.chars().count();
            let key = Key::new(path, text, cursor);
            let started = Instant::now();
            suggest.ask(Model::Haiku, &root, path, text, cursor);
            while suggest.busy() && started.elapsed() < Duration::from_secs(30) {
                let events = suggest.poll();
                suggest.dispatch();
                for event in events {
                    assert!(matches!(event, Event::Used(..)), "{event:?}");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let ghost = suggest.ghost(&key).map(str::to_owned);
            eprintln!("{:?} after {:?}", ghost, started.elapsed());
            answers.push(ghost.expect("a suggestion"));
        }
        assert!(answers[0].contains('+'), "{answers:?}");
        assert!(answers[1].contains('*'), "{answers:?}");
    }

    const FILE: &str = "use std::collections::HashMap;\n\n/// Counts how often each word occurs in `text`.\npub fn word_counts(text: &str) -> HashMap<String, usize> {\n    let mut counts = HashMap::new();\n    for word in text.split_whitespace() {\n";
    /// Lines typed at the caret, each finished in a pause: half end mid-word, half after `.`.
    const TYPED: [&str; 6] = [
        "        let lower = word.to_lowerc",
        "        *counts.entry(word.",
        "        let trimmed = word.trim_matc",
        "        if word.is_empty() {\n            continue;\n        }\n        counts.",
        "        let key = String::fr",
        "        let clean: String = word.chars().",
    ];

    fn ms(duration: Duration) -> u128 {
        duration.as_millis()
    }

    /// The middle value, or a note when no trial produced one.
    fn median(mut values: Vec<u128>) -> String {
        values.sort_unstable();
        values
            .get(values.len() / 2)
            .map_or_else(|| "no samples".into(), u128::to_string)
    }

    /// What one pause in typing brought: when the suggestion showed, when its turn ended,
    /// what it said, and the turns' usage.
    struct Pause {
        shown: Option<Duration>,
        done: Duration,
        ghost: Option<String>,
        used: Vec<usage::Usage>,
    }

    /// The application's frames after an edit to `text`, as `poll_suggest` runs them; a
    /// reply repaints at once, so a frame follows it within a few milliseconds.
    fn pause(suggest: &mut Suggest, root: &Path, text: &str) -> Pause {
        let path = Path::new("src/words.rs");
        let cursor = text.chars().count();
        let started = Instant::now();
        let ghost = suggest.take_ghost();
        suggest.edited(ghost, path, text, cursor);
        let key = Key::new(path, text, cursor);
        let mut pause = Pause {
            shown: None,
            done: Duration::ZERO,
            ghost: None,
            used: Vec::new(),
        };
        loop {
            let events = suggest.poll();
            suggest.dispatch();
            for event in events {
                match event {
                    Event::Used(_, used) => pause.used.push(used),
                    Event::Failed(error) => panic!("{error}"),
                }
            }
            suggest.warm(Model::Haiku, root);
            if let Some(ghost) = suggest.ghost(&key) {
                pause.shown.get_or_insert(started.elapsed());
                pause.ghost = Some(ghost.to_owned());
            }
            if suggest.wanted && suggest.last_edit.elapsed() >= suggest.delay {
                suggest.wanted = false;
                suggest.ask(Model::Haiku, root, path, text, cursor);
            } else if !suggest.wanted && !suggest.busy() {
                pause.done = started.elapsed();
                return pause;
            }
            assert!(started.elapsed() < Duration::from_secs(30), "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait for the session's warm-up turn, as when the project has been open a while.
    fn warmed(root: &Path) -> Suggest {
        let mut suggest = Suggest::default();
        suggest.warm(Model::Haiku, root);
        let started = Instant::now();
        while suggest
            .sessions
            .iter()
            .any(|session| !matches!(session.turn, Turn::Idle))
        {
            assert!(suggest.poll().iter().all(|e| matches!(e, Event::Used(..))));
            assert!(started.elapsed() < Duration::from_secs(30), "no warm-up");
            std::thread::sleep(Duration::from_millis(5));
        }
        suggest
    }

    /// Opt-in: times suggestions on the real `claude` CLI (Haiku) and prints a table.
    #[test]
    #[ignore = "runs the claude CLI and uses the subscription; run with --ignored"]
    fn speed() {
        let root = std::env::temp_dir();
        let mut first = Vec::new();
        for typed in TYPED {
            let mut suggest = warmed(&root);
            first.extend(
                pause(&mut suggest, &root, &format!("{FILE}{typed}"))
                    .shown
                    .map(ms),
            );
        }
        let mut suggest = warmed(&root);
        let (mut word, mut dot, mut through, mut busy) = (vec![], vec![], vec![], vec![]);
        let (mut line, mut whole, mut inputs) = (vec![], vec![], vec![]);
        for round in 0..2 {
            for typed in TYPED {
                let text = format!("{FILE}{typed}");
                let done = pause(&mut suggest, &root, &text);
                inputs.extend(done.used.iter().map(|used| used.input));
                let Some(shown) = done.shown else { continue };
                if typed.ends_with('.') {
                    dot.push(ms(shown));
                } else {
                    word.push(ms(shown));
                }
                let ghost = done.ghost.unwrap_or_default();
                if ghost.contains('\n') {
                    line.push(ms(shown));
                    whole.push(ms(done.done));
                }
                if round == 0 {
                    let next: String = ghost.chars().take(1).collect();
                    let along = pause(&mut suggest, &root, &format!("{text}{next}"));
                    inputs.extend(along.used.iter().map(|used| used.input));
                    through.extend(along.shown.map(ms));
                }
            }
        }
        // The next character typed 250 ms after a request was sent.
        for typed in TYPED.iter().chain(&TYPED) {
            let text = format!("{FILE}{typed}");
            let earlier: String = text.chars().take(text.chars().count() - 1).collect();
            let path = Path::new("src/words.rs");
            suggest.dismiss();
            suggest.ask(Model::Haiku, &root, path, &earlier, earlier.chars().count());
            std::thread::sleep(Duration::from_millis(250));
            let done = pause(&mut suggest, &root, &text);
            inputs.extend(done.used.iter().map(|used| used.input));
            busy.push(ms(done.shown.unwrap_or(done.done)));
        }
        eprintln!(
            "first suggestion (ms): {} of {first:?}",
            median(first.clone())
        );
        eprintln!("pause mid-word (ms): {} of {word:?}", median(word.clone()));
        eprintln!("pause after `.` (ms): {} of {dot:?}", median(dot.clone()));
        eprintln!(
            "typing along (ms): {} of {through:?}",
            median(through.clone())
        );
        eprintln!(
            "edit during a request (ms): {} of {busy:?}",
            median(busy.clone())
        );
        if !line.is_empty() {
            eprintln!(
                "multi-line: first line {} / whole {} ms",
                median(line),
                median(whole)
            );
        }
        let turns = inputs.len() as u64;
        eprintln!(
            "input tokens per turn: {} over {turns} turns",
            inputs.iter().sum::<u64>() / turns.max(1)
        );
    }
}
