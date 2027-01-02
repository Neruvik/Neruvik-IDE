//! What the editor and the debugger say to each other.
//!
//! The debugger runs in a process of its own. It starts the adapter of a language, speaks the
//! Debug Adapter Protocol with it, and keeps what there is to see: the call stack, the variables
//! and the output. The editor asks the plugins of languages how to start a program, sends what
//! the person does, and draws. It asks for the next [`Update`], one request at a time; the answer
//! comes once something has changed.

mod breakpoints;

pub use breakpoints::{Breakpoint, Exceptions, Hits, Lines, Look};

use neruvik_plugin_api::Identity;
use neruvik_plugin_api::debuggers::Dialect;
use neruvik_plugin_api::targets::PathPair;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

pub const PLUGIN: &str = "neruvik-debugger";
pub const CAPABILITY: &str = "neruvik.debugger.v1";
/// Takes [`Start`] and gives [`Started`]. The session before it ends first. It fails with
/// the reason when the adapter does not start.
pub const START: &str = "debugger/start";
/// Takes the number of a session and gives its next [`Update`].
pub const NEXT: &str = "debugger/next";
/// Takes [`Act`].
pub const ACT: &str = "debugger/act";
/// Takes the number of a session, and ends its adapter and its program.
pub const END: &str = "debugger/end";

pub fn identity() -> Identity {
    Identity {
        id: "neruvik.debugger".into(),
        protocol_version: neruvik_plugin_api::VERSION,
        capabilities: vec![CAPABILITY.into()],
    }
}

/// A program, as the editor would start it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Tool {
    /// Its path and its arguments.
    pub command: Vec<String>,
    /// All variables: the worker has none of its own.
    pub variables: BTreeMap<String, String>,
    pub directory: PathBuf,
}

/// A program to debug.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Start {
    /// A number that the editor picks, to tell one session from another.
    pub session: u64,
    pub root: PathBuf,
    pub adapter: Tool,
    /// What the adapter gets to start the program.
    pub launch: Value,
    pub dialect: Dialect,
    /// See [`neruvik_plugin_api::debuggers::Debugger::counted`].
    pub counted: Option<String>,
    /// It waits for programs of others.
    pub listens: bool,
    /// The name of the program, for the panel.
    pub program: String,
    /// By the absolute paths of the files.
    pub breakpoints: BTreeMap<PathBuf, Lines>,
    pub exceptions: Exceptions,
    pub watches: Vec<String>,
    pub locale: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Started {
    /// The process of the adapter, and on Unix its process group too. When the worker is gone and
    /// this is not, the editor ends it.
    pub adapter: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Act {
    pub session: u64,
    /// How many of them there were in the session, with this one.
    pub number: u64,
    pub action: Action,
}

/// What the person does.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// A command of the Debug Adapter Protocol, such as `continue` or `next`.
    Command(String),
    Stop,
    Breakpoints {
        file: PathBuf,
        lines: Lines,
    },
    Exceptions(Exceptions),
    Watches(Vec<String>),
    /// Calculates an expression once, and writes it to the output.
    Ask(String),
    Frame(usize),
    /// Opens or folds the variable at a place.
    Press(String),
    /// Gives the variable at a place the value of an expression.
    Change {
        place: String,
        value: String,
    },
    /// Where the files of the project are in each of its run targets.
    Paths(Vec<Vec<PathPair>>),
}

/// What there is to see of a session.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub state: State,
    pub frames: Vec<StackFrame>,
    /// The chosen one.
    pub frame: usize,
    pub variables: Vec<Variable>,
    pub output: String,
    /// The parts of the output that the program did not write, such as the text of a breakpoint.
    pub notes: Vec<Range<usize>>,
    /// The program, for the panel.
    pub program: String,
    pub abilities: Abilities,
    /// The names of the projects whose windows wait at the same port, with this one.
    pub sharing: Vec<String>,
    /// The file of the last program that is of none of them. It goes on without a debugger.
    pub stranger: Option<String>,
    /// How many programs have connected, of this project and of none.
    pub met: (u64, u64),
}

impl View {
    pub fn new(program: String) -> Self {
        Self {
            state: State::Starting,
            frames: Vec::new(),
            frame: 0,
            variables: Vec::new(),
            output: String::new(),
            notes: Vec::new(),
            program,
            abilities: Abilities::default(),
            sharing: Vec::new(),
            stranger: None,
            met: (0, 0),
        }
    }

    /// What is different from before. None when nothing is.
    pub fn since(&self, before: &Self) -> Option<Update> {
        fn changed<T: Clone + PartialEq>(now: &T, before: &T) -> Option<T> {
            (now != before).then(|| now.clone())
        }
        let output = match self.output.strip_prefix(&before.output) {
            Some("") => None,
            Some(more) => Some(Output::More(more.to_owned())),
            // Its start was cut.
            None => Some(Output::Whole(self.output.clone())),
        };
        let update = Update {
            state: changed(&self.state, &before.state),
            frames: changed(&self.frames, &before.frames),
            frame: changed(&self.frame, &before.frame),
            variables: changed(&self.variables, &before.variables),
            output,
            notes: changed(&self.notes, &before.notes),
            program: changed(&self.program, &before.program),
            abilities: changed(&self.abilities, &before.abilities),
            sharing: changed(&self.sharing, &before.sharing),
            stranger: changed(&self.stranger, &before.stranger).flatten(),
            met: changed(&self.met, &before.met),
            ..Update::default()
        };
        (update != Update::default()).then_some(update)
    }

    /// The program goes on, and its values are gone.
    pub fn go_on(&mut self) {
        self.state = State::Running;
        self.frames.clear();
        self.variables.clear();
    }

    /// Whether the value of a row can be changed.
    pub fn can_change(&self, row: &Variable) -> bool {
        self.abilities.changes && row.depth > 0 && row.parent != 0
    }

    /// Takes what is different.
    pub fn take(&mut self, update: Update) {
        fn put<T>(place: &mut T, value: Option<T>) {
            if let Some(value) = value {
                *place = value;
            }
        }
        put(&mut self.state, update.state);
        put(&mut self.frames, update.frames);
        put(&mut self.frame, update.frame);
        put(&mut self.variables, update.variables);
        match update.output {
            Some(Output::More(more)) => self.output.push_str(&more),
            Some(Output::Whole(output)) => self.output = output,
            None => {}
        }
        put(&mut self.notes, update.notes);
        put(&mut self.program, update.program);
        put(&mut self.abilities, update.abilities);
        put(&mut self.sharing, update.sharing);
        put(&mut self.met, update.met);
        if update.stranger.is_some() {
            self.stranger = update.stranger;
        }
    }
}

/// What the adapter can do.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Abilities {
    /// A running program can be paused.
    pub pauses: bool,
    /// Variables can get another value.
    pub changes: bool,
}

impl Default for Abilities {
    fn default() -> Self {
        Self {
            pauses: true,
            changes: false,
        }
    }
}

/// What has changed since the update before.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Update {
    /// The number of the last [`Act`] that it knows of.
    pub act: u64,
    pub state: Option<State>,
    pub frames: Option<Vec<StackFrame>>,
    pub frame: Option<usize>,
    pub variables: Option<Vec<Variable>>,
    pub output: Option<Output>,
    pub notes: Option<Vec<Range<usize>>>,
    pub program: Option<String>,
    pub abilities: Option<Abilities>,
    pub sharing: Option<Vec<String>>,
    pub stranger: Option<String>,
    pub met: Option<(u64, u64)>,
    /// The program stopped at a new place, which the editor shows.
    pub stopped: bool,
    /// The variables are read again, so a value that is being typed has no place any more.
    pub reread: bool,
    /// Why a variable did not get its new value.
    pub unchanged: Option<String>,
    /// Why the adapter did not start the program. The session has to be ended.
    pub refused: Option<String>,
    /// The session is gone, and nothing more comes.
    pub ended: bool,
}

/// What was added to the output.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    More(String),
    Whole(String),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum State {
    Starting,
    Running,
    Stopped {
        thread: i64,
        reason: String,
        /// What went wrong, for an exception.
        about: String,
    },
    Ended(String),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StackFrame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// From 1, as the adapter counts.
    pub line: usize,
    /// It is in a file of the project, and not in a library.
    pub own: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub kind: String,
    /// Children to ask for, 0 when there are none.
    pub reference: i64,
    /// The number of what it is in.
    pub parent: i64,
    pub depth: usize,
    pub expanded: bool,
    /// The names on the way to it. No two rows have the same.
    pub place: String,
    /// It had another value when the program stopped before.
    pub changed: bool,
    /// The expression that stands for it, when the adapter says it.
    pub expression: Option<String>,
    /// The value as the language writes it, when the adapter says that.
    pub code: Option<String>,
    /// The value is why there is none.
    pub failed: bool,
}

/// The place of the group with the watched expressions.
pub const WATCHED: &str = "watched";

impl Variable {
    /// A group such as the locals, which has no value.
    pub fn is_scope(&self) -> bool {
        self.depth == 0
    }

    /// The group of the watched expressions.
    pub fn is_watched(&self) -> bool {
        self.place == WATCHED
    }

    /// A watched expression, and not something in its value.
    pub fn is_watch(&self) -> bool {
        self.depth == 1 && self.place.starts_with(WATCHED)
    }

    /// A group without its rows.
    pub fn scope(name: String, place: String, reference: i64) -> Self {
        Self {
            name,
            value: String::new(),
            kind: "scope".into(),
            reference,
            parent: 0,
            depth: 0,
            expanded: false,
            place,
            changed: false,
            expression: None,
            code: None,
            failed: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_has_changed_is_told() {
        let mut worker = View::new("app".into());
        let mut editor = worker.clone();
        assert_eq!(worker.since(&editor), None);
        worker.state = State::Running;
        worker.output = "one\n".into();
        let update = worker.since(&editor).expect("something is new");
        assert_eq!(update.frames, None);
        editor.take(update);
        worker.output.push_str("two\n");
        let update = worker.since(&editor).expect("something is new");
        assert_eq!(update.output, Some(Output::More("two\n".into())));
        editor.take(update);
        assert_eq!(editor, worker);
        worker.output.drain(..4);
        let update = worker.since(&editor).expect("something is new");
        assert_eq!(update.output, Some(Output::Whole("two\n".into())));
        editor.take(update);
        assert_eq!(editor, worker);
    }

    #[test]
    fn breakpoints_survive_the_way() {
        let lines = Lines::from([(
            4,
            Breakpoint {
                hits: Some(Hits::Every(2)),
                ..Breakpoint::default()
            },
        )]);
        let action = Action::Breakpoints {
            file: "/p/a.py".into(),
            lines,
        };
        let text = serde_json::to_string(&action).expect("JSON");
        assert_eq!(
            serde_json::from_str::<Action>(&text).expect("the same"),
            action
        );
    }
}
