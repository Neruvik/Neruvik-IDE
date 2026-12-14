//! Code suggested while typing: gray text after the caret that Tab accepts.
//!
//! The suggestions come from the person's Claude subscription through the `claude` CLI,
//! with the model chosen in the preferences (Haiku by default).
//! A new process per suggestion takes seconds to start, so one process stays open and
//! every request is a new turn of its session; after `TURNS` turns it is replaced by a
//! process started a few turns earlier, so the growing history does not slow the
//! answers down. The process gets no tools, MCP servers, settings or skills: only the
//! excerpt around the caret goes in.

use crate::{usage, workspace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// The pause in typing after which a suggestion is asked for.
pub const DELAY: Duration = Duration::from_millis(300);
/// The characters before and after the caret that go along.
const BEFORE: usize = 3_000;
const AFTER: usize = 1_000;
/// The longest suggestion, in lines.
const MAX_LINES: usize = 8;
/// Turns a process answers before it is replaced.
const TURNS: u32 = 20;
/// The turn after which the replacement starts, so that it is ready in time.
const SPARE_AT: u32 = TURNS - 3;
const NOTHING: &str = "<none>";
const CURSOR: &str = "<CURSOR>";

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

/// What a finished turn brings to the application.
#[derive(Debug)]
pub enum Event {
    /// A turn's tokens and cost, for the project's usage.
    Used(usage::Usage),
    /// The CLI cannot answer: suggestions stop until they are turned on again.
    Failed(String),
}

/// A suggestion asked for, with what cleaning its answer needs.
#[derive(Debug, PartialEq)]
struct Request {
    key: Key,
    message: String,
    /// The current line up to the caret, and the text after the caret.
    line: String,
    after: String,
}

/// The suggestions of the application.
pub struct Suggest {
    session: Option<Session>,
    spare: Option<Session>,
    /// The request the session works on, and the newest one waiting behind it.
    asked: Option<Request>,
    queued: Option<Request>,
    ghost: Option<(Key, String)>,
    /// An edit happened and no suggestion was asked for since.
    pub wanted: bool,
    pub last_edit: Instant,
    /// Why the CLI failed; nothing is asked until suggestions are turned on again.
    failed: Option<String>,
    reported: bool,
    /// The model the processes run; another one starts them again.
    model: Model,
}

impl Default for Suggest {
    fn default() -> Self {
        Self {
            session: None,
            spare: None,
            asked: None,
            queued: None,
            ghost: None,
            wanted: false,
            last_edit: Instant::now(),
            failed: None,
            reported: false,
            model: Model::default(),
        }
    }
}

impl Suggest {
    /// The text changed: the suggestion on screen goes, a new one is due after `DELAY`.
    pub fn edited(&mut self) {
        self.ghost = None;
        self.queued = None;
        self.wanted = true;
        self.last_edit = Instant::now();
    }

    /// The caret moved or the person dismissed the suggestion.
    pub fn dismiss(&mut self) {
        self.ghost = None;
        self.queued = None;
        self.wanted = false;
    }

    /// Stop the processes and forget a failure, as when suggestions are turned off.
    pub fn stop(&mut self) {
        *self = Self::default();
    }

    pub fn busy(&self) -> bool {
        self.asked.is_some() || self.queued.is_some()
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
            .filter(|(at, _)| at == key)
            .map(|(_, text)| text.as_str())
    }

    /// Take the suggestion to insert it.
    pub fn accept(&mut self, key: &Key) -> Option<String> {
        self.ghost
            .take_if(|(at, _)| at == key)
            .map(|(_, text)| text)
    }

    /// Ask for a suggestion at the caret. A request already running is answered first
    /// and its answer dropped; only the newest one waits.
    pub fn ask(&mut self, model: Model, root: &Path, path: &Path, text: &str, cursor: usize) {
        if self.failed.is_some() {
            return;
        }
        let Some(request) = request(path, text, cursor) else {
            return;
        };
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.root != root)
            || self.model != model
        {
            self.session = None;
            self.spare = None;
            self.asked = None;
        }
        self.model = model;
        self.queued = Some(request);
        self.send(root);
    }

    fn send(&mut self, root: &Path) {
        if self.asked.is_some() {
            return;
        }
        let Some(request) = self.queued.take() else {
            return;
        };
        if self.session.is_none() {
            match self
                .spare
                .take()
                .map_or_else(|| Session::start(root, self.model), Ok)
            {
                Ok(session) => self.session = Some(session),
                Err(error) => return self.fail(error),
            }
        }
        let Some(session) = &mut self.session else {
            return;
        };
        if let Err(error) = session.send(&request.message) {
            return self.fail(error);
        }
        if session.turns > SPARE_AT && self.spare.is_none() {
            self.spare = Session::start(root, self.model).ok();
        }
        self.asked = Some(request);
    }

    fn fail(&mut self, error: String) {
        let reported = self.reported;
        self.stop();
        self.failed = Some(error);
        self.reported = reported;
    }

    /// Take the session's answer, send the newest waiting request, and return what the
    /// application has to handle.
    pub fn poll(&mut self, root: &Path) -> Vec<Event> {
        let mut events = Vec::new();
        if let Some(session) = &mut self.session {
            let reply = match session.replies.try_recv() {
                Ok(reply) => Some(reply),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Reply::Error(String::new())),
            };
            match reply {
                Some(Reply::Answer { text, usage }) => {
                    events.push(Event::Used(charge(&mut session.cost, usage)));
                    let worn = session.turns >= TURNS;
                    if let Some(asked) = self.asked.take()
                        && self.queued.is_none()
                    {
                        self.ghost =
                            clean(&text, &asked.line, &asked.after).map(|text| (asked.key, text));
                    }
                    if worn {
                        self.session = self.spare.take();
                    }
                    self.send(root);
                }
                Some(Reply::Error(error)) => self.fail(error),
                None => {}
            }
        }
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

impl crate::App {
    /// Take the answers, and ask for a suggestion once typing paused.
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
        for event in self.suggest.poll(&root) {
            match event {
                Event::Used(run) => match usage::record(&root, &run) {
                    Ok(total) => self.usage_today = total,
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
        if self.suggest.busy() {
            // The answer arrives on another thread: look for it soon.
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if !self.suggest.wanted {
            return;
        }
        let idle = self.suggest.last_edit.elapsed();
        if idle < DELAY {
            ctx.request_repaint_after(DELAY.saturating_sub(idle));
            return;
        }
        self.suggest.wanted = false;
        let Some(tab) = self.active.map(|index| &self.tabs[index]) else {
            return;
        };
        if self.carets.is_multi()
            || tab.external()
            || usage::over_budget(&self.usage_today, budget).is_some()
        {
            return;
        }
        let model = self.preferences.suggestion_model;
        self.suggest
            .ask(model, &root, &tab.relative, &tab.text, tab.cursor);
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

/// What the reader thread passes on.
enum Reply {
    Answer {
        text: String,
        usage: Option<usage::Usage>,
    },
    Error(String),
}

/// One `claude` process and the turns it answered.
struct Session {
    root: PathBuf,
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Reply>,
    turns: u32,
    /// The CLI reports the session's cost so far; a turn costs the difference.
    cost: f64,
}

impl Session {
    fn start(root: &Path, model: Model) -> Result<Self, String> {
        if workspace::locate("claude").is_none() {
            return Err(t!("editor.suggest.missing").into_owned());
        }
        let mut command = workspace::tool("claude");
        command
            .args(arguments(model))
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err(t!("editor.suggest.ended").into_owned());
        };
        let (sender, replies) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Some(reply) = serde_json::from_str(&line).ok().and_then(|v| reply(&v)) else {
                    continue;
                };
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            root: root.to_path_buf(),
            child,
            stdin,
            replies,
            turns: 0,
            cost: 0.0,
        })
    }

    fn send(&mut self, message: &str) -> Result<(), String> {
        let line = json!({"type": "user", "message": {"role": "user", "content": message}});
        writeln!(self.stdin, "{line}")
            .and_then(|()| self.stdin.flush())
            .map_err(|error| error.to_string())?;
        self.turns += 1;
        Ok(())
    }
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

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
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

/// The request for a suggestion at `cursor` (in characters), or none when the caret is
/// not at the end of its line: a suggestion inside a line would cover its rest.
fn request(path: &Path, text: &str, cursor: usize) -> Option<Request> {
    let at = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(byte, _)| byte);
    let (before, after) = text.split_at(at);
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
        after: after.to_owned(),
    })
}

/// The text to show from the model's answer, or none when there is nothing to add.
fn clean(answer: &str, line: &str, after: &str) -> Option<String> {
    let mut text = crate::inline_agent::code(answer);
    if text.trim() == NOTHING || text.trim().is_empty() {
        return None;
    }
    // The answer may repeat the line up to the caret: its indentation on an empty
    // line, or the code typed so far.
    let typed = if line.trim().is_empty() {
        line
    } else {
        line.trim_start()
    };
    if let Some(rest) = text.strip_prefix(typed) {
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
                for event in suggest.poll(&root) {
                    assert!(matches!(event, Event::Used(_)), "{event:?}");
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
}
