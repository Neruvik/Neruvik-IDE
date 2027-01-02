//! The debugger, as the editor sees it. Breakpoints are set in the gutter, F5 starts the program,
//! and when it stops Neruvik shows the call stack and the variables, steps, and goes on.
//!
//! The adapter and the program belong to the plugin `neruvik-debugger`, which speaks the Debug
//! Adapter Protocol; [`link`] is the way to it. [`plugins`] bring the adapters of languages, and
//! [`adapters`] those of the settings. Breakpoints stay here, so nothing that ends the worker
//! takes them away.

mod adapters;
mod breakpoints;
pub(crate) mod link;
pub(crate) mod plugins;
#[cfg(test)]
mod programs_from_outside;
#[cfg(test)]
mod real_adapters;
pub(crate) mod setup;

pub use adapters::Adapter;
pub use breakpoints::summary;
pub use neruvik_debugger::{
    Breakpoint, Exceptions, Hits, Lines, Look, StackFrame, State, Variable,
};

use crate::{App, Context, Path, PathBuf, name, workspace};
use link::{Link, Told};
use neruvik_debugger::{Action, Start, Update, View};
use neruvik_plugin_api::debuggers::Debugger as About;
use neruvik_plugin_api::targets::PathPair;
use neruvik_plugin_host::Error;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Deref,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Instant,
};

pub struct Session {
    link: Link,
    /// As the worker told it.
    view: View,
    /// The last action after which the view was cleared here, and not by the worker.
    cleared: u64,
    /// When it started or went on.
    pub since: Instant,
    /// The port where it waits for one program after another.
    pub listens: Option<u16>,
    /// What a program has in its request to come here.
    pub key: String,
    /// Programs of nobody that the person does not want to hear of any more.
    hidden: HashSet<String>,
    /// What the plugin says about its debugger. That of the settings has nothing to say.
    pub(crate) about: About,
    /// Where the files of the project are in the run targets, until the worker knows it.
    paths: Option<Receiver<Vec<Vec<PathPair>>>>,
    /// The variable whose value is being changed.
    pub edit: Option<ValueEdit>,
}

impl Deref for Session {
    type Target = View;

    fn deref(&self) -> &View {
        &self.view
    }
}

/// A new value while it is typed.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueEdit {
    /// The place of the variable.
    pub place: String,
    pub text: String,
    /// Why the value was not taken.
    pub error: Option<String>,
    /// It was opened just now, and gets the keyboard.
    pub fresh: bool,
}

/// A watched expression while it is typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewWatch {
    /// The one that it takes the place of.
    pub old: Option<String>,
    pub text: String,
    /// It was opened just now, and gets the keyboard.
    pub fresh: bool,
}

/// An expression to calculate once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub text: String,
    past: Vec<String>,
    /// How far back in them the arrow keys went.
    back: usize,
}

impl Question {
    /// Goes to an older one, or to a newer one.
    pub fn walk(&mut self, older: bool) {
        self.back = if older {
            (self.back + 1).min(self.past.len())
        } else {
            self.back.saturating_sub(1)
        };
        let text = self.past.len().checked_sub(self.back);
        self.text = text
            .and_then(|at| self.past.get(at))
            .cloned()
            .unwrap_or_default();
    }

    /// Takes what was written.
    pub fn send(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.text).trim().to_owned();
        self.back = 0;
        if text.is_empty() {
            return None;
        }
        self.past.retain(|past| *past != text);
        self.past.push(text.clone());
        Some(text)
    }
}

/// What F5 waits for.
enum Preparing {
    /// Which debuggers the plugins have.
    List {
        listen: bool,
    },
    File(Box<Asked>),
}

/// What a plugin is asked to start.
#[derive(Default)]
struct Wish {
    /// The open file.
    open: Option<PathBuf>,
    /// The name of the program, when it is known before.
    program: Option<String>,
    /// Programs of others are awaited at this port.
    listen: Option<u16>,
    /// The key of the project, for them.
    key: String,
}

/// A plugin says how to start a file or the project.
struct Asked {
    /// The name of the file. That of a project is known once it is built.
    program: Option<String>,
    about: About,
    listen: Option<u16>,
    key: String,
    paths: Option<Receiver<Vec<Vec<PathPair>>>>,
    answer: Receiver<Result<plugins::Prepared, String>>,
    progress: plugins::Progress,
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.progress.cancel.set();
    }
}

/// Breakpoints, the session, and what comes before it.
#[derive(Default)]
pub struct Debugger {
    pub session: Option<Session>,
    /// Lines from 0 by file, relative to the project.
    pub breakpoints: BTreeMap<PathBuf, Lines>,
    pub exceptions: Exceptions,
    /// The settings of a breakpoint that are open.
    pub settings: Option<crate::ui::breakpoint::Settings>,
    /// A class of exceptions while it is typed.
    pub new_class: Option<String>,
    /// The expressions whose values are shown at each stop.
    pub watches: Vec<String>,
    /// One of them while it is typed.
    pub new_watch: Option<NewWatch>,
    /// The field below the output, and what was written there before.
    pub question: Question,
    /// The breakpoints are shown in place of the call stack.
    pub lists_breakpoints: bool,
    /// The debuggers of plugins.
    pub(crate) known: plugins::Known,
    preparing: Option<Preparing>,
    /// The pages of debuggers in the settings.
    pub(crate) pages: setup::Pages,
    /// The number of the last session.
    number: u64,
    pub error: Option<String>,
    /// The frames from outside of the project are shown.
    pub outside: bool,
    /// The lines with breakpoints of files that are not open, as the panel shows them.
    pub texts: HashMap<PathBuf, Vec<String>>,
}

impl Debugger {
    pub fn active(&self) -> bool {
        self.is_preparing()
            || self
                .session
                .as_ref()
                .is_some_and(|session| !matches!(session.state, State::Ended(_)))
    }

    /// Plugins are asked before the program starts.
    pub fn is_preparing(&self) -> bool {
        self.preparing.is_some()
    }

    /// A plugin has the program built.
    pub fn is_building(&self) -> bool {
        matches!(&self.preparing, Some(Preparing::File(asked))
            if asked.progress.building.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn stop_preparing(&mut self) {
        self.preparing = None;
    }

    /// The breakpoint lines of a file.
    pub fn lines(&self, path: &Path) -> Vec<usize> {
        self.breakpoints
            .get(path)
            .map_or_else(Vec::new, |lines| lines.keys().copied().collect())
    }

    pub fn breakpoint(&self, path: &Path, line: usize) -> Option<&Breakpoint> {
        self.breakpoints.get(path)?.get(&line)
    }

    /// The line, from 0, where the program stopped in this file.
    pub fn stopped_at(&self, root: &Path, path: &Path) -> Option<usize> {
        let session = self.session.as_ref()?;
        if !matches!(session.state, State::Stopped { .. }) {
            return None;
        }
        let frame = session.frames.get(session.frame)?;
        let full = root.join(path);
        let same = frame.path.as_ref().is_some_and(|stopped| {
            stopped == &full || dunce::canonicalize(stopped).ok() == dunce::canonicalize(&full).ok()
        });
        same.then(|| frame.line.saturating_sub(1))
    }
}

/// What kind of program the debugger starts.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A file of another language, with the adapter for it in the settings.
    Other(PathBuf, Box<Adapter>),
    /// A file with the debugger of a plugin.
    Plugin(PathBuf, plugins::Found),
    /// The project, with the debugger of a plugin.
    Project(plugins::Found),
}

impl Session {
    fn new(link: Link, program: String) -> Self {
        Self {
            link,
            view: View::new(program),
            cleared: 0,
            since: Instant::now(),
            listens: None,
            key: String::new(),
            hidden: HashSet::new(),
            about: About::default(),
            paths: None,
            edit: None,
        }
    }

    /// Opens a row for a new value.
    pub fn edit(&mut self, index: usize) {
        let row = self.variables.get(index).cloned();
        let Some(row) = row.filter(|row| self.can_change(row)) else {
            return;
        };
        self.edit = Some(ValueEdit {
            place: row.place,
            text: row.code.unwrap_or(row.value),
            error: None,
            fresh: true,
        });
    }

    /// Asks for the new value.
    pub fn change(&mut self) {
        let Some(edit) = &self.edit else {
            return;
        };
        if self.variables.iter().any(|row| row.place == edit.place) {
            let (place, value) = (edit.place.clone(), edit.text.clone());
            self.link.send(Action::Change { place, value });
        } else {
            self.edit = None;
        }
    }

    /// Calculates an expression, and writes it and its value to the output.
    pub fn ask(&mut self, expression: &str) {
        self.link.send(Action::Ask(expression.to_owned()));
    }

    /// Continue, step or pause the program.
    pub fn command(&mut self, command: &str) {
        let pauses = command == "pause";
        if !pauses && !matches!(self.state, State::Stopped { .. }) {
            return;
        }
        self.link.send(Action::Command(command.to_owned()));
        if !pauses {
            // What is shown belongs to a stop that is over.
            self.view.go_on();
            self.cleared = self.link.sent;
            self.since = Instant::now();
            self.edit = None;
        }
    }

    pub fn stop(&mut self) {
        self.link.send(Action::Stop);
    }

    /// The file of a program that is nobody's, unless it is hidden.
    pub fn stranger(&self) -> Option<&str> {
        let stranger = self.stranger.as_deref();
        stranger.filter(|path| !self.hidden.contains(*path))
    }

    pub fn hide_stranger(&mut self) {
        let stranger = self.stranger.clone();
        self.hidden.extend(stranger);
    }

    /// Shows the values of a frame.
    pub fn select_frame(&mut self, index: usize) {
        if index >= self.frames.len() {
            return;
        }
        self.link.send(Action::Frame(index));
        self.view.frame = index;
        self.view.variables.clear();
        self.cleared = self.link.sent;
        self.edit = None;
    }

    /// Show or hide a variable's children, also at the next stop.
    pub fn press(&mut self, index: usize) {
        if let Some(row) = self.variables.get(index) {
            let place = row.place.clone();
            self.link.send(Action::Press(place));
        }
    }

    /// Tells where the files of the project are, once the run targets have said it.
    fn tell_paths(&mut self) {
        let targets = match self.paths.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(targets)) => targets,
            Some(Err(TryRecvError::Disconnected)) => Vec::new(),
        };
        self.paths = None;
        self.link.send(Action::Paths(targets));
    }

    /// Takes what the worker told. True when the program stopped at a new place.
    fn take(&mut self, mut update: Update) -> bool {
        if update.act < self.cleared {
            // It is from before the last step or frame. The worker tells all of this again after it.
            update.state = None;
            update.frames = None;
            update.frame = None;
            update.variables = None;
            update.stopped = false;
        }
        if let Some(edit) = &mut self.edit
            && update.unchanged.is_some()
        {
            edit.error = update.unchanged.take();
            edit.fresh = true;
        }
        if update.reread {
            self.edit = None;
        }
        if update.state == Some(State::Running) && self.state != State::Running {
            self.since = Instant::now();
        }
        let stopped = update.stopped;
        self.view.take(update);
        stopped
    }
}

impl App {
    /// Set or clear a breakpoint; a running session learns of it at once.
    pub(super) fn toggle_breakpoint(&mut self, path: &Path, line: usize) {
        let there = self.debugger.breakpoint(path, line).is_some();
        let breakpoint = (!there).then(Breakpoint::default);
        self.change_breakpoint(path, line, breakpoint);
    }

    /// Puts a breakpoint in a line in place of the one there, or takes it away.
    pub(super) fn change_breakpoint(
        &mut self,
        path: &Path,
        line: usize,
        breakpoint: Option<Breakpoint>,
    ) {
        let breakpoints = &mut self.debugger.breakpoints;
        let lines = breakpoints.entry(path.to_path_buf()).or_default();
        match breakpoint {
            Some(breakpoint) => lines.insert(line, breakpoint),
            None => lines.remove(&line),
        };
        let lines = lines.clone();
        self.debugger.texts.remove(path);
        if let (Some(session), Some(root)) = (
            self.debugger.session.as_mut(),
            self.workspace.as_ref().map(|w| w.root().to_path_buf()),
        ) {
            let file = root.join(path);
            session.link.send(Action::Breakpoints { file, lines });
        }
    }

    /// A running session learns of other exceptions at once.
    pub(super) fn exceptions_changed(&mut self) {
        let debugger = &mut self.debugger;
        if let Some(session) = &mut debugger.session {
            let exceptions = debugger.exceptions.clone();
            session.link.send(Action::Exceptions(exceptions));
        }
    }

    /// F5: continue a stopped program, or start one: the open file, or the
    /// project.
    pub(super) fn start_debugging(&mut self, ctx: &Context) {
        if let Some(session) = &mut self.debugger.session {
            if matches!(session.state, State::Stopped { .. }) {
                session.command("continue");
                return;
            }
            if !matches!(session.state, State::Ended(_)) {
                return;
            }
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        self.panels.show(crate::Dock::Debug);
        self.debugger.error = None;
        self.ask_debug_plugins(ctx);
        if self.debugger.known.poll() {
            self.debugger.preparing = Some(Preparing::List { listen: false });
            return;
        }
        let target = match self.debug_target() {
            Ok(target) => target,
            Err(error) => {
                self.debugger.error = Some(error);
                return;
            }
        };
        match target {
            Target::Plugin(path, found) => {
                let wish = Wish {
                    program: Some(name(&path)),
                    open: Some(path),
                    ..Wish::default()
                };
                self.prepare_plugin(wish, found, ctx);
            }
            Target::Project(found) => {
                let wish = Wish {
                    open: self.active.map(|index| self.tabs[index].relative.clone()),
                    ..Wish::default()
                };
                self.prepare_plugin(wish, found, ctx);
            }
            Target::Other(path, adapter) => {
                self.launch_debugger(&path, &adapter, &root, ctx);
            }
        }
    }

    /// Waits for programs that somebody else starts, such as a web server.
    pub(super) fn listen_for_programs(&mut self, ctx: &Context) {
        if self.workspace.is_none() || self.debugger.active() {
            return;
        }
        self.panels.show(crate::Dock::Debug);
        self.listen_quietly(ctx);
    }

    /// The same, without a look at the panel.
    fn listen_quietly(&mut self, ctx: &Context) {
        self.debugger.error = None;
        self.ask_debug_plugins(ctx);
        if self.debugger.known.poll() {
            self.debugger.preparing = Some(Preparing::List { listen: true });
            return;
        }
        let found = self.listener().cloned();
        let Some((found, listens)) = found.and_then(|it| Some((it.clone(), it.debugger.listens?)))
        else {
            self.debugger.error = Some(t!("debugger.error.nobody_listens").into_owned());
            return;
        };
        let settings = self.workspace.as_ref().map(|it| &it.settings);
        let port = settings.and_then(|it| it.debug_port);
        let wish = Wish {
            listen: Some(port.unwrap_or(listens.port)),
            key: self.debug_key(),
            ..Wish::default()
        };
        self.prepare_plugin(wish, found, ctx);
    }

    /// What a program has in its request to come to this project.
    pub(super) fn debug_key(&self) -> String {
        let Some(workspace) = &self.workspace else {
            return String::new();
        };
        let own = workspace.settings.debug_key.as_ref();
        own.cloned()
            .unwrap_or_else(|| key_of(&name(workspace.root())))
    }

    /// The debugger that can wait for the programs of the project.
    pub(super) fn listener(&self) -> Option<&plugins::Found> {
        let root = self.workspace.as_ref()?.root();
        let open = self.active.map(|index| &*self.tabs[index].relative);
        self.debugger.known.find_listener(open, root)
    }

    /// Asks the run targets where the files of the project are in them, on a thread.
    fn ask_paths(&self, ctx: &Context) -> Option<Receiver<Vec<Vec<PathPair>>>> {
        let launcher = self.launcher(self.workspace.as_ref()?);
        let (sender, paths) = mpsc::channel();
        let (tools, ctx) = (workspace::tools_dir(), ctx.clone());
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let ask = |target: &crate::run_targets::Target| {
                let cancel = crate::run_targets::Cancel::default();
                launcher.paths(&target.saved.id, &cancel).pairs
            };
            let _ = sender.send(launcher.targets.iter().map(ask).collect());
            ctx.request_repaint();
        });
        Some(paths)
    }

    /// The running session shows the values of the expressions as they are now.
    pub(super) fn watches_changed(&mut self) {
        let debugger = &mut self.debugger;
        if let Some(session) = &mut debugger.session {
            session.link.send(Action::Watches(debugger.watches.clone()));
        }
    }

    /// What F5 would start, or why nothing.
    pub(super) fn debug_target(&self) -> Result<Target, String> {
        let active = self.active.map(|index| self.tabs[index].relative.clone());
        let root = self.workspace.as_ref().map(crate::Workspace::root);
        let settings = self.workspace.as_ref().map(|workspace| &workspace.settings);
        let adapters = settings.map_or(&[][..], |settings| &settings.debuggers);
        let adapter = active
            .as_ref()
            .and_then(|path| adapters::find(path, adapters));
        match &active {
            Some(path) if let Some(adapter) = adapter => {
                Ok(Target::Other(path.clone(), Box::new(adapter)))
            }
            Some(path) if let Some(found) = self.debugger.known.find(path) => {
                Ok(Target::Plugin(path.clone(), found.clone()))
            }
            _ if let Some(found) = root.and_then(|root| self.debugger.known.find_project(root)) => {
                Ok(Target::Project(found.clone()))
            }
            _ if self.debugger.known.is_asking() => Err(t!("debugger.asks_plugins").into_owned()),
            _ => Err(match self.debugger.known.problem() {
                Some(problem) => problem.to_owned(),
                None => t!("debugger.error.unsupported_file").into_owned(),
            }),
        }
    }

    /// Starts a file with an adapter of the settings.
    fn launch_debugger(&mut self, file: &Path, adapter: &Adapter, root: &Path, ctx: &Context) {
        let program = root.join(file);
        let command = adapters::filled(&adapter.command, &program, root);
        let prepared = plugins::Prepared {
            tool: link::tool(&command, BTreeMap::new(), root.to_path_buf()),
            arguments: adapter.launch(&program, root),
            dialect: neruvik_plugin_api::debuggers::Dialect::default(),
            scratch: None,
        };
        // Some arguments name a directory in place of it.
        let session = self.open_session(prepared, name(file), (None, false), ctx);
        self.debugger.session = session;
    }

    /// Has the worker start an adapter, in place of the one before.
    fn open_session(
        &mut self,
        prepared: plugins::Prepared,
        program: String,
        (counted, listens): (Option<String>, bool),
        ctx: &Context,
    ) -> Option<Session> {
        let root = self.workspace.as_ref()?.root().to_path_buf();
        let debugger = &mut self.debugger;
        debugger.number += 1;
        let breakpoints = debugger.breakpoints.iter();
        let breakpoints = breakpoints.map(|(path, lines)| (root.join(path), lines.clone()));
        let start = Start {
            session: debugger.number,
            breakpoints: breakpoints.collect(),
            root,
            adapter: prepared.tool,
            launch: prepared.arguments,
            dialect: prepared.dialect,
            counted,
            listens,
            program: program.clone(),
            exceptions: debugger.exceptions.clone(),
            watches: debugger.watches.clone(),
            locale: rust_i18n::locale().to_string(),
        };
        let link = Link::start(&mut self.debugger_host, start, prepared.scratch, ctx);
        Some(Session::new(link, program))
    }

    /// The plugins are only asked once somebody wants to debug.
    pub(super) fn ask_debug_plugins(&mut self, ctx: &Context) {
        if self.workspace.is_some() {
            let plugins = self.debug_plugins.plugins();
            self.debugger.known.ask(&plugins, ctx);
        }
    }

    /// Asks a plugin how to start a file or the project, on a thread. A project has
    /// no name for its program yet.
    fn prepare_plugin(&mut self, wish: Wish, found: plugins::Found, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|it| it.root().to_path_buf()) else {
            return;
        };
        let Wish {
            open,
            program,
            listen,
            key,
        } = wish;
        let paths = listen.and_then(|_| self.ask_paths(ctx));
        let about = found.debugger.clone();
        let plugins = self.debugger.known.plugins();
        let settings = self.workspace.as_ref().map(|it| &it.settings);
        let adapter = settings.map_or_else(Vec::new, |it| it.adapter_of(&about.id));
        let progress = plugins::Progress::default();
        let (sender, answer) = mpsc::channel();
        let asked_key = key.clone();
        let (path, seen) = (open.map(|open| root.join(open)), progress.clone());
        let (tools, ctx) = (workspace::tools_dir(), ctx.clone());
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let asked = plugins::Asked {
                file: path.as_deref(),
                root: &root,
                listen,
                key: asked_key,
                adapter,
            };
            let prepared = plugins::prepare(&plugins, &found, asked, &seen);
            let _ = sender.send(prepared);
            ctx.request_repaint();
        });
        self.debugger.session = None;
        self.debugger.preparing = Some(Preparing::File(Box::new(Asked {
            program,
            about,
            listen,
            key,
            paths,
            answer,
            progress,
        })));
    }

    /// Starts what waited for plugins.
    fn poll_debug_plugins(&mut self, ctx: &Context) {
        let asking = self.debugger.known.poll();
        let asked = match &mut self.debugger.preparing {
            Some(Preparing::File(asked)) => asked,
            Some(Preparing::List { listen }) if !asking => {
                let listen = *listen;
                self.debugger.preparing = None;
                if listen {
                    self.listen_for_programs(ctx);
                } else {
                    self.start_debugging(ctx);
                }
                return;
            }
            _ => return,
        };
        let answer = match asked.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.debugger.preparing = None;
                return;
            }
        };
        let program = asked.program.take();
        let (about, listens) = (std::mem::take(&mut asked.about), asked.listen);
        let key = std::mem::take(&mut asked.key);
        let paths = asked.paths.take();
        self.debugger.preparing = None;
        let prepared = match answer {
            Ok(prepared) => prepared,
            Err(error) => {
                self.debugger.error = Some(error);
                return;
            }
        };
        // That of a project is in the arguments.
        let named = || prepared.arguments["program"].as_str().map(Path::new);
        let program = program.or_else(|| named().map(name)).unwrap_or_default();
        let counted = about.counted.clone();
        let session = self.open_session(prepared, program, (counted, listens.is_some()), ctx);
        self.debugger.session = session.map(|session| Session {
            listens,
            key,
            about,
            paths,
            ..session
        });
    }

    /// Follow the build and the program: show where it stopped.
    pub(super) fn poll_debugger(&mut self, ctx: &Context) {
        self.poll_debug_plugins(ctx);
        self.poll_debugger_pages(ctx);
        let Some(session) = &mut self.debugger.session else {
            return;
        };
        session.tell_paths();
        let mut stopped = false;
        while let Ok(told) = session.link.told.try_recv() {
            let refused = match told {
                Told::Update(mut update) => {
                    let refused = update.refused.take();
                    stopped |= session.take(*update);
                    refused
                }
                Told::Refused(reason) => Some(reason),
                Told::Failed(error) => {
                    stopped = false;
                    session.view.go_on();
                    session.view.state = State::Ended(failure(&error));
                    session.edit = None;
                    None
                }
            };
            if refused.is_some() {
                self.debugger.error = refused;
                self.debugger.session = None;
                return;
            }
        }
        if stopped {
            self.show_frame();
        }
    }

    /// F10, F11, Shift+F11 while the program is stopped.
    pub(super) fn debug_step(&mut self, command: &str) {
        if let Some(session) = &mut self.debugger.session {
            session.command(command);
        }
    }

    /// Open the selected frame's file at its line.
    pub(super) fn show_frame(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Some(frame) = self
            .debugger
            .session
            .as_ref()
            .and_then(|session| session.frames.get(session.frame))
            .cloned()
        else {
            return;
        };
        let Some(path) = frame.path else {
            return;
        };
        let relative = path
            .strip_prefix(&root)
            .map(Path::to_path_buf)
            .or_else(|_| {
                dunce::canonicalize(&path).map(|full| {
                    full.strip_prefix(dunce::canonicalize(&root).unwrap_or_default())
                        .map(Path::to_path_buf)
                        .unwrap_or(full)
                })
            })
            .unwrap_or(path);
        self.open_at(
            &relative,
            crate::language::Position {
                line: frame.line.saturating_sub(1),
                character: 0,
            },
        );
    }
}

/// The key of a project without one of its own. It can stand in an address as it is.
fn key_of(project: &str) -> String {
    let letters = project.to_lowercase();
    let words = letters.split(|letter: char| !letter.is_ascii_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    format!("neruvik-{}", words.join("-"))
        .trim_end_matches('-')
        .to_owned()
}

/// Why the worker does nothing. The next start gets a new one.
fn failure(error: &Error) -> String {
    match error {
        Error::Missing | Error::Installation | Error::Incompatible | Error::Manifest(_) => {
            t!("debugger.worker.missing")
        }
        _ => t!("debugger.worker.failed"),
    }
    .into_owned()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A session without a worker: [`stop`] is what it would tell.
    pub(crate) fn session() -> Session {
        Session::new(Link::silent(), "app.py".into())
    }

    /// The program stopped in `total`, with these locals.
    pub(crate) fn stop(session: &mut Session, root: &Path, locals: &[Variable]) {
        let frame = |id, name: &str, line, path: Option<&Path>| StackFrame {
            id,
            name: name.into(),
            path: path.map(Path::to_path_buf),
            line,
            own: path.is_some_and(|path| path.starts_with(root)),
        };
        let file = root.join("app.py");
        let library = Path::new("/usr/lib/python3/runpy.py");
        let scope = |name: &str, place: &str, reference, expanded| Variable {
            expanded,
            ..Variable::scope(name.into(), place.into(), reference)
        };
        let mut variables = vec![scope("Watched", neruvik_debugger::WATCHED, -1, true)];
        variables.push(scope("Locals", "0 Locals", 1, true));
        variables.extend_from_slice(locals);
        variables.push(scope("Globals", "1 Globals", 2, false));
        let update = Update {
            act: session.link.sent,
            state: Some(State::Stopped {
                thread: 1,
                reason: "breakpoint".into(),
                about: String::new(),
            }),
            frames: Some(vec![
                frame(1, "sum", 3, Some(library)),
                frame(2, "total", 9, Some(&file)),
                frame(3, "<module>", 15, Some(&file)),
                frame(4, "_run_code", 88, None),
            ]),
            frame: Some(1),
            variables: Some(variables),
            stopped: true,
            ..Update::default()
        };
        assert!(session.take(update));
    }

    /// A row below the locals.
    pub(crate) fn local(name: &str, value: &str, kind: &str) -> Variable {
        Variable {
            value: value.into(),
            kind: kind.into(),
            parent: 1,
            depth: 1,
            ..Variable::scope(name.into(), format!("0 Locals\n{name}#1"), 0)
        }
    }

    #[test]
    fn what_was_told_before_a_step_does_not_come_back() {
        let root = std::env::temp_dir();
        let mut session = session();
        stop(&mut session, &root, &[local("n", "1", "int")]);
        let late = Update {
            act: session.link.sent,
            variables: Some(vec![local("n", "1", "int")]),
            output: Some(neruvik_debugger::Output::More("hello".into())),
            stopped: true,
            ..Update::default()
        };
        session.command("next");
        assert!(session.state == State::Running && session.frames.is_empty());
        assert!(!session.take(late));
        assert_eq!(session.variables, []);
        assert_eq!(session.output, "hello");
        stop(&mut session, &root, &[]);
        assert_eq!(session.frames.len(), 4);
    }

    #[test]
    fn the_key_of_a_project_fits_an_address() {
        for (project, key) in [
            ("Mój Sklep 2", "neruvik-m-j-sklep-2"),
            ("shop_api", "neruvik-shop-api"),
            ("\u{17c}", "neruvik"),
        ] {
            assert_eq!(key_of(project), key);
        }
    }

    #[test]
    fn breakpoints_toggle_per_file() {
        let mut debugger = Debugger::default();
        debugger
            .breakpoints
            .entry("a.py".into())
            .or_default()
            .insert(3, Breakpoint::default());
        assert_eq!(debugger.lines(Path::new("a.py")), [3]);
        assert_eq!(debugger.lines(Path::new("b.py")), Vec::<usize>::new());
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    /// A minimal Debug Adapter Protocol server: it stops at the first breakpoint, shows
    /// one frame with one variable that has a child, and ends on continue.
    const ADAPTER: &str = r#"
import json, sys
seq = 0
def send(message):
    global seq
    seq += 1
    message["seq"] = seq
    body = json.dumps(message).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()
def read():
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(length))
breakpoint = None
program = None
while True:
    request = read()
    command = request["command"]
    arguments = request.get("arguments", {})
    body = {}
    if command == "launch":
        program = arguments["program"]
    if command == "setBreakpoints":
        breakpoint = arguments["breakpoints"][0]["line"] if arguments["breakpoints"] else None
        body = {"breakpoints": [{"verified": True, "line": b["line"]} for b in arguments["breakpoints"]]}
    if command == "stackTrace":
        body = {"stackFrames": [{"id": 7, "name": "main", "line": breakpoint, "column": 1, "source": {"path": program}}]}
    if command == "scopes":
        body = {"scopes": [{"name": "Locals", "variablesReference": 1, "expensive": False}]}
    if command == "variables":
        if arguments["variablesReference"] == 1:
            body = {"variables": [{"name": "point", "value": "Point", "type": "Point", "variablesReference": 2}]}
        else:
            body = {"variables": [{"name": "x", "value": "3", "type": "int", "variablesReference": 0}]}
    send({"type": "response", "request_seq": request["seq"], "command": command, "success": True, "body": body})
    if command == "initialize":
        send({"type": "event", "event": "initialized"})
    if command == "configurationDone":
        send({"type": "event", "event": "output", "body": {"category": "stdout", "output": "hello\n"}})
        send({"type": "event", "event": "stopped", "body": {"reason": "breakpoint", "threadId": 1}})
    if command == "continue":
        send({"type": "event", "event": "exited", "body": {"exitCode": 0}})
        send({"type": "event", "event": "terminated"})
    if command == "disconnect":
        sys.exit(0)
"#;

    /// F5, until the plugins have said what they know.
    pub(super) fn start(app: &mut App, ctx: &Context) {
        app.start_debugging(ctx);
        assert!(wait(app, ctx, |app| !app.debugger.is_preparing()));
    }

    pub(super) fn wait(app: &mut App, ctx: &Context, done: impl Fn(&App) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            app.poll_debugger(ctx);
            if done(app) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    #[ignore = "needs Python, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
    fn a_program_stops_at_a_breakpoint_shows_variables_and_ends() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = temp.path();
        fs::write(root.join("app.py"), "a = 1\nb = 2\nprint(a + b)\n")
            .map_err(|e| e.to_string())?;
        let adapter = root.join("adapter.py");
        fs::write(&adapter, ADAPTER).map_err(|e| e.to_string())?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        if let Some(workspace) = &mut app.workspace {
            workspace.settings.debug_adapter =
                vec!["python3".into(), adapter.display().to_string()];
        }
        app.open_tab(Path::new("app.py"));
        app.toggle_breakpoint(Path::new("app.py"), 1);
        start(&mut app, &ctx);
        assert!(app.debugger.error.is_none(), "{:?}", app.debugger.error);
        let stopped = wait(&mut app, &ctx, |app| {
            app.debugger
                .session
                .as_ref()
                .is_some_and(|session| session.variables.iter().any(|row| row.name == "point"))
        });
        let session = app.debugger.session.as_ref().ok_or("no session")?;
        assert!(stopped, "{:?} {:?}", session.state, session.variables);
        assert!(matches!(&session.state, State::Stopped { reason, .. } if reason == "breakpoint"));
        assert_eq!(session.frames[0].line, 2);
        assert_eq!(session.output, "hello\n");
        assert_eq!(app.debugger.stopped_at(root, Path::new("app.py")), Some(1));
        let at = app.active.map(|index| app.tabs[index].relative.clone());
        assert_eq!(at.as_deref(), Some(Path::new("app.py")));
        // The variable's children open under it.
        let point = session
            .variables
            .iter()
            .position(|row| row.name == "point")
            .ok_or("no point")?;
        app.debugger
            .session
            .as_mut()
            .ok_or("no session")?
            .press(point);
        let opened = wait(&mut app, &ctx, |app| {
            app.debugger.session.as_ref().is_some_and(|session| {
                session
                    .variables
                    .get(point + 1)
                    .is_some_and(|row| row.name == "x" && row.depth == 2)
            })
        });
        assert!(
            opened,
            "{:?}",
            app.debugger.session.as_ref().map(|s| &s.variables)
        );
        start(&mut app, &ctx);
        let ended = wait(&mut app, &ctx, |app| !app.debugger.active());
        let session = app.debugger.session.as_ref().ok_or("no session")?;
        assert!(ended, "{:?}", session.state);
        assert!(
            matches!(&session.state, State::Ended(why) if why.contains("ended")),
            "{:?}",
            session.state
        );
        Ok(())
    }

    /// The worker is killed, as if it had crashed, under an adapter that does not notice.
    #[cfg(unix)]
    #[test]
    #[ignore = "needs Python, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
    fn a_crash_ends_the_program_and_keeps_the_editor() {
        let temp = tempfile::tempdir().expect("a directory");
        let root = temp.path();
        fs::write(root.join("app.py"), "a = 1\nb = 2\n").expect("a file");
        let mut deaf = "open('pid', 'w').write(str(__import__('os').getpid()))\n".to_owned();
        deaf.push_str(&ADAPTER.replacen("sys.exit(0)", "__import__('time').sleep(60)", 1));
        fs::write(root.join("adapter.py"), deaf).expect("a file");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        if let Some(workspace) = &mut app.workspace {
            let adapter = root.join("adapter.py").display().to_string();
            workspace.settings.debug_adapter = vec!["python3".into(), adapter];
        }
        let file = Path::new("app.py");
        app.open_tab(file);
        app.toggle_breakpoint(file, 1);
        let stopped = |app: &App| value(app, "point").is_some();
        start(&mut app, &ctx);
        assert!(wait(&mut app, &ctx, stopped), "{:?}", app.debugger.error);

        let signal = |signal: &str, process: &str| {
            let sent = std::process::Command::new("kill")
                .args([signal, process])
                .stderr(std::process::Stdio::null())
                .status();
            sent.is_ok_and(|status| status.success())
        };
        let adapter = fs::read_to_string(root.join("pid")).expect("a number");
        let neruvik_plugin_host::Status::Running { pid, .. } = app.debugger_host.status() else {
            panic!("no worker");
        };
        assert!(signal("-9", &pid.to_string()));
        assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
        let now = session(&app);
        assert!(matches!(&now.state, State::Ended(why) if why.contains("stopped working")));
        assert!(now.variables.is_empty() && now.output == "hello\n");
        let asked = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &adapter])
            .output()
            .expect("ps");
        let left = String::from_utf8_lossy(&asked.stdout).trim().to_owned();
        assert!(left.is_empty() || left.starts_with('Z'), "{left}");
        assert_eq!(app.debugger.lines(file), [1]);

        start(&mut app, &ctx);
        assert!(wait(&mut app, &ctx, stopped), "{:?}", app.debugger.error);
    }

    const PHP: &str = r#"<?php
class Cart {
    protected ?string $note = null;

    public function __construct(private array $items) {}
    public function total(float $discount): float {
        $total = 0;
        foreach ($this->items as $name => $item) {
            $total += $item;
        }
        return $total * (1 - $discount);
    }
}
echo "Zażółć\n";
$cart = new Cart(['a "b" \\ ż' => 100, 'many' => 64.5]);
$many = range(1, 250);
echo $cart->total(0.5), "\n";
fwrite(STDERR, "done\n");
exit(3);
"#;

    pub(super) fn session(app: &App) -> &Session {
        app.debugger.session.as_ref().expect("a session")
    }

    pub(super) fn value<'a>(app: &'a App, name: &str) -> Option<&'a str> {
        let mut rows = session(app).variables.iter();
        rows.find(|row| row.name == name).map(|row| &*row.value)
    }

    pub(super) fn press(app: &mut App, name: &str) {
        let mut rows = session(app).variables.iter();
        let index = rows.position(|row| row.name == name).expect(name);
        let session = app.debugger.session.as_mut().expect("a session");
        session.press(index);
    }

    #[test]
    #[ignore = "needs PHP with Xdebug 3, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
    fn php_stops_steps_and_ends_under_xdebug() {
        let temp = tempfile::tempdir().expect("a directory");
        let root = temp.path().join("mój sklep");
        fs::create_dir(&root).expect("a directory");
        fs::write(root.join("cart.php"), PHP).expect("a file");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        let file = Path::new("cart.php");
        app.open_tab(file);
        app.toggle_breakpoint(file, 8);
        start(&mut app, &ctx);
        let at = |app: &App, line: usize, name: &str| {
            let frame = session(app).frames.first();
            frame.is_some_and(|frame| frame.line == line) && value(app, name).is_some()
        };
        assert!(
            wait(&mut app, &ctx, |app| at(app, 9, "$total")),
            "{:?} {:?}",
            session(&app).state,
            session(&app).output
        );
        assert_eq!(app.debugger.stopped_at(&root, file), Some(8));
        assert!(!session(&app).abilities.pauses);
        let names: Vec<&str> = session(&app).frames.iter().map(|it| &*it.name).collect();
        assert_eq!(names, ["Cart->total", "{main}"]);
        assert_eq!(value(&app, "$item"), Some("100"));
        assert_eq!(value(&app, "$name"), Some(r#""a "b" \ ż""#));
        assert_eq!(value(&app, "$this"), Some("2 properties"));
        press(&mut app, "$this");
        assert!(wait(&mut app, &ctx, |app| value(app, "items").is_some()));
        press(&mut app, "items");
        assert!(wait(&mut app, &ctx, |app| value(app, "many").is_some()));
        assert_eq!(value(&app, r#"a "b" \ ż"#), Some("100"));

        // A breakpoint that comes while the program is stopped counts at once.
        // Nothing runs in the line with the brace, so the next one has to do.
        app.toggle_breakpoint(file, 9);
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| at(app, 9, "$total")));
        assert_eq!(value(&app, "$item"), Some("64.5"));
        let total = session(&app)
            .variables
            .iter()
            .find(|row| row.name == "$total");
        assert!(total.is_some_and(|row| row.changed));
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| at(app, 11, "$total")));
        app.debug_step("stepOut");
        assert!(wait(&mut app, &ctx, |app| at(app, 17, "$many")));
        press(&mut app, "$many");
        assert!(wait(&mut app, &ctx, |app| value(app, "\u{2026}").is_some()));
        assert_eq!(value(&app, "\u{2026}"), Some("150 more"));
        press(&mut app, "\u{2026}");
        assert!(wait(&mut app, &ctx, |app| value(app, "150").is_some()));
        app.debug_step("next");
        assert!(wait(&mut app, &ctx, |app| at(app, 18, "$cart")));
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
        let session = session(&app);
        assert!(matches!(&session.state, State::Ended(why) if why.contains("code 3")));
        assert_eq!(session.output, "Zażółć\n82.25\ndone\n");
    }

    const SHOP: &str = r#"<?php
class Cart {
    private $items = ['a' => 1];
    public function add(int $n): int {
        $sum = $n + $this->items['a'];
        return $sum;
    }
}
class Lost extends RuntimeException {}
$rate = 2;
$cart = new Cart;
for ($i = 1; $i <= 6; $i++) {
    $cart->add($i);
}
try { throw new Lost('found'); } catch (Lost $e) {}
echo $undefined ?? 'rate ', $rate, "\n";
echo $missing;
throw new LogicException('end');
"#;

    fn change(app: &mut App, ctx: &Context, (name, text): (&str, &str)) -> Option<String> {
        let mut rows = session(app).variables.iter();
        let index = rows.position(|row| row.name == name).expect(name);
        let session = app.debugger.session.as_mut().expect("a session");
        session.edit(index);
        session.edit.as_mut().expect("a field").text = text.into();
        session.change();
        let done = |app: &App| {
            let edit = app
                .debugger
                .session
                .as_ref()
                .and_then(|it| it.edit.as_ref());
            edit.is_none_or(|edit| edit.error.is_some())
        };
        assert!(wait(app, ctx, done), "{name}");
        let rows = |app: &App| {
            app.debugger
                .session
                .as_ref()
                .is_some_and(|it| it.variables.len() > 5)
        };
        assert!(wait(app, ctx, rows), "{name}");
        let edit = app.debugger.session.as_mut().and_then(|it| it.edit.take());
        edit.and_then(|edit| edit.error)
    }

    #[test]
    #[ignore = "needs PHP with Xdebug 3, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
    fn php_has_conditions_exceptions_and_new_values() {
        let temp = tempfile::tempdir().expect("a directory");
        fs::write(temp.path().join("shop.php"), SHOP).expect("a file");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(temp.path(), &ctx);
        let file = Path::new("shop.php");
        app.open_tab(file);
        let mut set = |line: usize, condition: &str, hits: Option<Hits>, log: &str, off: bool| {
            let (condition, log) = (condition.to_owned(), log.to_owned());
            let breakpoint = Breakpoint {
                off,
                condition,
                hits,
                log,
            };
            app.change_breakpoint(file, line, Some(breakpoint));
        };
        set(4, "$n > 2", Some(Hits::From(2)), "", false);
        set(
            5,
            "$n % 2 == 0",
            None,
            "{$n}: {$sum} {$this->items} {nope(}",
            false,
        );
        set(11, "", None, "", true);
        set(12, "$i >", None, "", false);
        app.debugger.exceptions.errors = true;
        app.debugger
            .exceptions
            .classes
            .insert("\\Lost".into(), true);
        start(&mut app, &ctx);
        let at = |app: &App, line: usize, name: &str| {
            let frame = session(app).frames.first();
            frame.is_some_and(|frame| frame.line == line) && value(app, name).is_some()
        };
        assert!(wait(&mut app, &ctx, |app| at(app, 5, "$n")));
        assert_eq!(
            value(&app, "$n"),
            Some("4"),
            "the second hit of the condition"
        );
        let output = &session(&app).output;
        assert!(output.contains("2: 3 1 element {"), "{output}");
        assert!(output.contains("shop.php:13: Xdebug cannot read the condition $i >"));

        // The global variables are there in every function, and all can be changed.
        press(&mut app, "Globals");
        assert!(wait(&mut app, &ctx, |app| value(app, "$rate").is_some()));
        assert_eq!(change(&mut app, &ctx, ("$n", "10 * 2")), None);
        assert!(wait(&mut app, &ctx, |app| value(app, "$n") == Some("20")));
        assert!(wait(&mut app, &ctx, |app| value(app, "$rate").is_some()));
        assert_eq!(change(&mut app, &ctx, ("$rate", "$n + 1")), None);
        assert!(wait(&mut app, &ctx, |app| value(app, "$rate") == Some("21")));
        press(&mut app, "$this");
        assert!(wait(&mut app, &ctx, |app| value(app, "items").is_some()));
        assert_eq!(
            change(&mut app, &ctx, ("items", "['a' => 5, 'b' => 6]")),
            None
        );
        assert!(wait(&mut app, &ctx, |app| value(app, "items")
            == Some("2 elements")));
        assert!(change(&mut app, &ctx, ("$n", "1 +")).is_some());
        assert!(change(&mut app, &ctx, ("$this", "1")).is_some());
        // The private property of an object in another function.
        app.debugger
            .session
            .as_mut()
            .expect("a session")
            .select_frame(1);
        assert!(wait(&mut app, &ctx, |app| value(app, "$cart").is_some()));
        assert_eq!(change(&mut app, &ctx, ("$i", "5")), None);
        assert!(wait(&mut app, &ctx, |app| value(app, "$i") == Some("5")));

        // Exceptions and warnings say what is wrong.
        app.change_breakpoint(file, 4, None);
        let about = |app: &App, wanted: &str| {
            matches!(&session(app).state,
            State::Stopped { about, .. } if about.contains(wanted))
        };
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| about(app, "Lost: found")
            && at(app, 15, "$cart")));
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| about(
            app,
            "Warning: Undefined variable $missing"
        )));
        assert!(session(&app).output.contains("rate 21"));
        app.debug_step("continue");
        let uncaught = "Uncaught LogicException: end";
        assert!(wait(&mut app, &ctx, |app| about(app, uncaught)
            && !session(app).frames.is_empty()));
        assert_eq!(session(&app).frames[0].line, 18);
        app.debug_step("continue");
        assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
    }
}
