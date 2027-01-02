//! The scenario format: a JSON file naming a fixture project and the steps a person takes
//! in it, with the state they expect to see. See `docs/qa/README.md`.
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use egui::os::OperatingSystem;
use egui::{Event, Key, Modifiers};
use serde::Deserialize;

use super::fakes::{AgentTurn, CommandReply, HttpReply};

/// How long an `expect` step waits for the app to reach the expected state by default.
pub const DEFAULT_TIMEOUT_MS: u64 = 3000;

/// A pretended system.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct System {
    /// `linux`, `macos` or `windows`.
    pub os: String,
    /// The directory of the project there, instead of the real one.
    #[serde(default)]
    pub root: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub name: String,
    /// The catalog entry the scenario covers, such as `editing.goto-line`.
    pub feature: String,
    /// A folder under `qa/fixtures`, copied to a fresh temporary project for each run.
    pub fixture: String,
    /// Make the fixture a Git repository with one commit of all its files.
    #[serde(default)]
    pub git: bool,
    /// Text files added to the copy of the fixture, before the Git commit. `${HTTP}` in
    /// them is the address of the `http` server, and `${WS}` the same address as `ws://`.
    #[serde(default)]
    pub files: BTreeMap<PathBuf, String>,
    /// Large files, as a text and how many times it is repeated. `${N}` in the text is the
    /// number of the copy, from 1.
    #[serde(default)]
    pub repeated_files: BTreeMap<PathBuf, (String, usize)>,
    /// `git` and `write_file` steps that prepare the project before the app opens it.
    #[serde(default)]
    pub setup: Vec<Step>,
    /// What the agent's CLI does in each of its runs. Without any, no agent is installed.
    #[serde(default)]
    pub agent: Vec<AgentTurn>,
    /// Language servers by the name of their program, such as `rust-analyzer`, with the
    /// result they give for each method. Without any, language servers are off.
    #[serde(default)]
    pub language_servers: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// Programs that answer by their arguments, such as `docker`.
    #[serde(default)]
    pub commands: BTreeMap<String, Vec<CommandReply>>,
    /// The system that plugins with run targets are told this computer has, so that a scenario is
    /// the same on every system.
    #[serde(default)]
    pub system: Option<System>,
    /// Files in the home directory that plugins with run targets are told, such as `.ssh/config`.
    /// It is never the real one.
    #[serde(default)]
    pub home: BTreeMap<PathBuf, String>,
    /// What this computer knows already about run targets of the project: the values of fields, by
    /// the ID of the target. Headless only.
    #[serde(default)]
    pub computer: BTreeMap<String, BTreeMap<String, String>>,
    /// Replies of a local HTTP server, by method and path, such as `GET /users`.
    #[serde(default)]
    pub http: BTreeMap<String, HttpReply>,
    /// Preferences that differ from the defaults, as the preferences file stores them.
    #[serde(default)]
    pub preferences: serde_json::Map<String, serde_json::Value>,
    /// A known bug this scenario reproduces: the run must fail until the bug is fixed,
    /// and passing then asks to remove the marker. A link to the issue, or a description.
    #[serde(default)]
    pub known_issue: Option<String>,
    /// Why the scenario exists or what it works around, for the people who read it.
    #[serde(default, rename = "notes")]
    _notes: Option<String>,
    /// Where the scenario can run; both by default.
    #[serde(default = "Mode::all")]
    pub modes: Vec<Mode>,
    /// The platform whose shortcuts a headless run simulates; the host's by default.
    #[serde(default)]
    pub os: Option<Os>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Inside `cargo test`, without a window.
    Headless,
    /// The real binary in a real window, started with `--qa-script`.
    Live,
}

impl Mode {
    fn all() -> Vec<Self> {
        vec![Self::Headless, Self::Live]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl From<Os> for OperatingSystem {
    fn from(os: Os) -> Self {
        match os {
            Os::Mac => Self::Mac,
            Os::Windows => Self::Windows,
            Os::Linux => Self::Nix,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Open a file of the project in a tab, as clicking it in the tree does.
    Open(PathBuf),
    /// Key chords separated by spaces, such as `Mod+G` or `Shift+ArrowDown Enter`.
    /// `Mod` is Cmd on macOS and Ctrl elsewhere.
    Keys(String),
    /// Text typed on the keyboard; a newline presses Enter.
    Type(String),
    /// Text pasted from the clipboard.
    Paste(String),
    /// Click the widget whose accessible label is exactly this text, once it is on
    /// screen. Headless only.
    Click(String),
    /// Like `click`, with the middle button: it closes a tab. Headless only.
    MiddleClick(String),
    /// Like `click`, with the right button: it opens a context menu. Headless only.
    RightClick(String),
    /// Scroll the widget with exactly this accessible label into view, to click it next.
    ScrollTo(String),
    /// Click a place in the active editor's text.
    ClickText(ClickText),
    /// Drag with the left button from one place in the active editor's text to another.
    DragText(DragText),
    /// Drag the tab of a file from the pane with the focus to another place in the editor.
    DragTab(DragTab),
    /// Drop files of the project on the window, as from the system's file manager.
    DropFiles(Vec<PathBuf>),
    /// Run `git` with these arguments in the project, as a person would in a terminal.
    /// The command must succeed, unless it starts with `!`, as a conflicting merge does.
    Git(Vec<String>),
    /// Put the caret at a 1-based line and character column of the active tab.
    Caret([usize; 2]),
    /// Change a project file on disk behind the editor's back.
    WriteFile { path: PathBuf, text: String },
    /// Delete a project file on disk behind the editor's back.
    DeleteFile(PathBuf),
    /// Whether the window has the system's focus, as when switching apps and back.
    WindowFocus(bool),
    /// Open the Git panel and the diff of a changed file of the project, as clicking the
    /// file in the Changes list does.
    Diff(PathBuf),
    /// Open the comparison of an open file with its HEAD version, as the editor toolbar does.
    Compare(PathBuf),
    /// Open the view of a commit, by hash or revision such as `HEAD`.
    Commit(String),
    /// Let frames pass without input.
    Frames(u32),
    /// Wait until the app shows this state; fails after the timeout.
    Expect(Box<Expect>),
}

/// A click in the text. Lines and columns start at 1 and count what is on screen, so the
/// lines hidden in a fold do not count.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClickText {
    pub at: [usize; 2],
    /// 2 selects a word, 3 a line.
    #[serde(default = "one")]
    pub clicks: usize,
    /// The modifiers held, such as `Alt+Shift`.
    #[serde(default)]
    pub modifiers: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragText {
    pub from: [usize; 2],
    pub to: [usize; 2],
    #[serde(default)]
    pub modifiers: String,
}

/// Where the tab of `file` is let go: in the middle of a pane, counted from 1, or at a side.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragTab {
    pub file: PathBuf,
    #[serde(default = "one")]
    pub pane: usize,
    pub(crate) side: Option<crate::panes::Side>,
}

fn one() -> usize {
    1
}

/// What the app must show. Every field set must hold at once.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// The active tab's path relative to the project, with `/` separators.
    pub active: Option<String>,
    /// The open tabs, in order.
    pub tabs: Option<Vec<String>>,
    /// The file in front of each pane, from left to right and from top to bottom.
    pub panes: Option<Vec<String>>,
    /// The active tab's whole text.
    pub text: Option<String>,
    pub text_contains: Option<String>,
    pub text_lacks: Option<String>,
    /// A 1-based line of the active tab and its exact text.
    pub line: Option<(usize, String)>,
    /// The primary caret as a 1-based line and character column.
    pub cursor: Option<[usize; 2]>,
    /// The number of carets in the active editor.
    pub carets: Option<usize>,
    /// Whether the active tab has unsaved changes.
    pub dirty: Option<bool>,
    pub status_contains: Option<String>,
    /// Files on disk and their exact text.
    #[serde(default)]
    pub files: BTreeMap<PathBuf, String>,
    /// The last text the app copied to the clipboard.
    pub clipboard: Option<String>,
    /// A widget with this accessible label is on screen. Headless only.
    pub visible: Option<String>,
    /// No widget with this accessible label is on screen. Headless only.
    pub hidden: Option<String>,
    /// The values of fields, lists, switches and options by their accessible labels. Headless
    /// only.
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    /// The editor draws, or does not draw, this text. Unlike `text`, it leaves out the
    /// lines hidden in a fold.
    pub shown_contains: Option<String>,
    pub shown_lacks: Option<String>,
    /// The blame annotation of the caret's line, as "author hash subject", contains this.
    pub blame_contains: Option<String>,
    /// Whether an agent request is still running.
    pub agent_busy: Option<bool>,
    /// The agent's last answer contains this.
    pub answer_contains: Option<String>,
    /// The gray suggestion after the caret, exactly.
    pub suggestion: Option<String>,
    /// The project's Git repository.
    pub git: Option<GitExpect>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
}

/// What Git says about the project. Paths are sorted and have `/` separators.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitExpect {
    pub branch: Option<String>,
    /// The files with staged changes.
    pub staged: Option<Vec<String>>,
    /// The tracked files with changes that are not staged.
    pub unstaged: Option<Vec<String>>,
    pub untracked: Option<Vec<String>>,
    /// The files with merge conflicts.
    pub conflicted: Option<Vec<String>>,
    /// The subject of the last commit.
    pub subject: Option<String>,
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_MS
}

impl Step {
    /// Whether it needs the labels of widgets, which only a headless run knows.
    fn is_headless(&self) -> bool {
        match self {
            Self::Click(_) | Self::ScrollTo(_) | Self::MiddleClick(_) | Self::RightClick(_) => true,
            Self::Expect(expect) => {
                expect.visible.is_some() || expect.hidden.is_some() || !expect.values.is_empty()
            }
            _ => false,
        }
    }
}

impl Scenario {
    /// Read and check a scenario file.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be read, is not a valid scenario, or a key chord in it
    /// is not understood.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let scenario: Self =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if !scenario.computer.is_empty() && scenario.modes.contains(&Mode::Live) {
            let path = path.display();
            return Err(format!("{path}: `computer` works only in headless runs"));
        }
        for (index, step) in scenario.steps.iter().enumerate() {
            if step.is_headless() && scenario.modes.contains(&Mode::Live) {
                let (path, step) = (path.display(), index + 1);
                return Err(format!(
                    "{path}: step {step} works only headless, so it needs \"modes\": [\"headless\"]"
                ));
            }
            for os in [OperatingSystem::Mac, OperatingSystem::Nix] {
                match step {
                    Step::Keys(keys) => chords(keys, os).map(drop),
                    Step::ClickText(click) => modifiers(&click.modifiers, os).map(drop),
                    Step::DragText(drag) => modifiers(&drag.modifiers, os).map(drop),
                    _ => Ok(()),
                }
                .map_err(|e| format!("{}: step {}: {e}", path.display(), index + 1))?;
            }
        }
        Ok(scenario)
    }
}

/// One key press as the window would report it.
#[derive(Debug, Clone, PartialEq)]
pub struct Chord {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl Chord {
    /// The events a native window sends for this chord: copy, cut and paste shortcuts
    /// become their own events, as egui-winit makes them; `clipboard` is what a paste gives.
    pub fn events(&self, clipboard: &str) -> Vec<Event> {
        let command = self.modifiers.command;
        let press = match self.key {
            Key::C if command => Some(Event::Copy),
            Key::X if command => Some(Event::Cut),
            Key::V if command => Some(Event::Paste(clipboard.replace("\r\n", "\n"))),
            _ => None,
        };
        let key = |pressed| Event::Key {
            key: self.key,
            physical_key: Some(self.key),
            pressed,
            repeat: false,
            modifiers: self.modifiers,
        };
        match press {
            Some(event) => vec![event, key(false)],
            None => vec![key(true), key(false)],
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}+{}", self.modifiers, self.key.name())
    }
}

/// Parse space-separated chords such as `Mod+Shift+K Enter` for the given platform.
///
/// # Errors
///
/// Fails on an unknown key or modifier, or on `Cmd` outside macOS.
pub fn chords(text: &str, os: OperatingSystem) -> Result<Vec<Chord>, String> {
    text.split_whitespace()
        .map(|chord| chord_for(chord, os))
        .collect()
}

fn chord_for(text: &str, os: OperatingSystem) -> Result<Chord, String> {
    let (held, key_name) = text.rsplit_once('+').unwrap_or(("", text));
    if key_name.is_empty() {
        return Err(format!("`{text}` has no key"));
    }
    let key =
        key_from_name(key_name).ok_or_else(|| format!("`{text}`: unknown key `{key_name}`"))?;
    Ok(Chord {
        key,
        modifiers: modifiers(held, os)?,
    })
}

/// Parse modifiers joined with `+`, such as `Alt+Shift`; an empty text holds none.
///
/// # Errors
///
/// Fails on an unknown modifier, or on `Cmd` outside macOS.
pub fn modifiers(text: &str, os: OperatingSystem) -> Result<Modifiers, String> {
    let mac = os == OperatingSystem::Mac;
    let mut modifiers = Modifiers::NONE;
    for part in text.split('+').filter(|part| !part.is_empty()) {
        match part {
            "Mod" | "Cmd" if mac => modifiers |= Modifiers::MAC_CMD | Modifiers::COMMAND,
            "Mod" | "Ctrl" if !mac => modifiers |= Modifiers::CTRL | Modifiers::COMMAND,
            "Ctrl" => modifiers |= Modifiers::CTRL,
            "Cmd" => return Err(format!("`{text}`: Cmd exists only on macOS; use Mod")),
            "Alt" | "Option" => modifiers |= Modifiers::ALT,
            "Shift" => modifiers |= Modifiers::SHIFT,
            other => return Err(format!("`{text}`: unknown modifier `{other}`")),
        }
    }
    Ok(modifiers)
}

fn key_from_name(name: &str) -> Option<Key> {
    Key::from_name(name).or_else(|| {
        let mut chars = name.chars();
        match (chars.next(), chars.next()) {
            (Some(letter), None) => Key::from_name(&letter.to_ascii_uppercase().to_string()),
            _ => None,
        }
    })
}

/// The modifiers held while the events were sent, for the frame's input state.
pub fn held(events: &[Event]) -> Modifiers {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Key { modifiers, .. } | Event::ModifiersChanged(modifiers) => Some(*modifiers),
            _ => None,
        })
        .fold(Modifiers::NONE, |all, modifiers| all | modifiers)
}

/// The events for typed text: printable runs become text, newlines press Enter.
pub fn typed(text: &str) -> Vec<Event> {
    let mut events = Vec::new();
    for (index, run) in text.split('\n').enumerate() {
        if index > 0 {
            events.extend(
                Chord {
                    key: Key::Enter,
                    modifiers: Modifiers::NONE,
                }
                .events(""),
            );
        }
        if !run.is_empty() {
            events.push(Event::Text(run.to_owned()));
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_means_cmd_on_mac_and_ctrl_elsewhere() {
        let mac = chords("Mod+G", OperatingSystem::Mac).unwrap();
        assert_eq!(mac[0].modifiers, Modifiers::MAC_CMD | Modifiers::COMMAND);
        let linux = chords("Mod+G", OperatingSystem::Nix).unwrap();
        assert_eq!(linux[0].modifiers, Modifiers::CTRL | Modifiers::COMMAND);
        assert_eq!(linux[0].key, Key::G);
    }

    #[test]
    fn chords_split_on_spaces_and_accept_lowercase_letters() {
        let keys = chords("Alt+Shift+ArrowDown Enter g", OperatingSystem::Nix).unwrap();
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0].modifiers, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(keys[0].key, Key::ArrowDown);
        assert_eq!(keys[2].key, Key::G);
    }

    #[test]
    fn unknown_names_and_cmd_off_mac_are_errors() {
        assert!(chords("Hyper+G", OperatingSystem::Nix).is_err());
        assert!(chords("Mod+Nope", OperatingSystem::Nix).is_err());
        assert!(chords("Cmd+G", OperatingSystem::Windows).is_err());
        assert!(chords("Mod+", OperatingSystem::Nix).is_err());
    }

    #[test]
    fn clipboard_shortcuts_become_clipboard_events() {
        let paste = chords("Mod+V", OperatingSystem::Nix).unwrap()[0].events("a\r\nb");
        assert_eq!(paste[0], Event::Paste("a\nb".into()));
        let copy = chords("Mod+C", OperatingSystem::Mac).unwrap()[0].events("");
        assert_eq!(copy[0], Event::Copy);
    }

    #[test]
    fn typed_newlines_press_enter() {
        let events = typed("ab\ncd");
        assert_eq!(events.len(), 4);
        assert_eq!(events[0], Event::Text("ab".into()));
        assert!(matches!(
            events[1],
            Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            }
        ));
    }
}
