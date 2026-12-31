//! Links from the output of a run to the files of the project.
//!
//! The panel asks about the rows that it draws. A thread finds the paths in them and looks whether
//! the files are there, so the thread that draws never reads the disk, and rows that nobody sees
//! cost nothing. What the output says decides only which files of the project are looked for: it
//! starts nothing and reaches no target.

mod escapes;
mod find;

pub(crate) use escapes::Escapes;
pub(crate) use find::{Link, links as links_in};

use crate::run_targets::paths::{self, PathMap, settled};
use crate::run_targets::{Cancel, Known, Launcher};
use crate::workspace;
use egui::Context;
use neruvik_plugin_api::targets::{Directory, PathPair};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

/// How much of a row is read. The panel shows less of it.
const LONGEST_ROW: usize = 4096;
/// Rows that are remembered; many more than fit on a screen.
const MOST_ROWS: usize = 1000;
/// Rows that wait for the thread. Others are asked about later, if they are still drawn: a quick
/// output passes many that nobody sees again.
const MOST_WAITING: usize = 64;

/// What leads from a printed path to a file of the project.
struct Finder {
    root: PathBuf,
    map: PathMap,
    start: Start,
}

/// Where the program started, for the relative paths that it prints.
enum Start {
    /// In this directory of the project, on this computer.
    Here(String),
    /// In this directory of its target, if it is known.
    There(Option<String>),
}

impl Finder {
    /// For a program on this computer in a directory of the project.
    fn here(root: &Path, directory: &str) -> Self {
        Self {
            root: root.to_path_buf(),
            map: PathMap::here(root),
            start: Start::Here(directory.to_owned()),
        }
    }

    /// For a program in a target. `root` is where it starts for the project's directory.
    fn there(
        project: &Path,
        directory: &Directory,
        pairs: &[PathPair],
        root: Option<String>,
    ) -> Self {
        let map = PathMap::new(project, pairs);
        let start = match (directory, root) {
            (Directory::Project(path), Some(root)) if path == "." => Some(root),
            (Directory::Project(path), root) => {
                let mapped = map.there(path);
                mapped.or_else(|| paths::join(&root?, path))
            }
            (Directory::Absolute(path), _) => Some(path.clone()),
            (Directory::Any, _) => None,
        };
        Self {
            root: project.to_path_buf(),
            map,
            start: Start::There(start),
        }
    }

    /// The path in the project of a file that a program names.
    fn resolve(&self, path: &str) -> Option<String> {
        let there = |path: String| paths::existing(&self.root, &path).map(|_| path);
        if paths::is_absolute(path) {
            return there(self.map.to_project(path)?);
        }
        let in_project = |directory: &str| paths::relative(directory, path).and_then(there);
        let started = match &self.start {
            Start::Here(directory) => in_project(directory),
            Start::There(start) => {
                let start = start.as_deref()?;
                // A program that starts outside the project speaks of files there.
                self.map.to_project(start)?;
                let path = paths::join(start, path);
                path.and_then(|path| self.map.to_project(&path))
                    .and_then(there)
            }
        };
        // Tools such as Cargo and Make also print paths from the top of the project.
        started.or_else(|| in_project("."))
    }
}

struct Question {
    finder: Arc<Finder>,
    about: u64,
    row: String,
}

struct Answer {
    about: u64,
    row: String,
    links: Arc<[Link]>,
}

#[derive(Default)]
struct Row {
    links: Option<Arc<[Link]>>,
    /// What was known when it was asked about.
    asked: Option<u64>,
    /// When it was drawn last.
    drawn: u64,
}

/// A target whose pairs of paths are found out once a program runs in it.
struct Ask {
    launcher: Launcher,
    target: String,
    directory: Directory,
}

/// Work that ends with this value, given up when it is dropped.
struct Asking {
    known: Receiver<Finder>,
    cancel: Cancel,
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

/// The links in the output of one run. They belong to its project and to the target as it was
/// when the run started.
pub(crate) struct Links {
    finder: Arc<Finder>,
    ask: Option<Ask>,
    asking: Option<Asking>,
    questions: Sender<Question>,
    answers: Receiver<Answer>,
    /// Questions without an answer yet.
    waiting: usize,
    rows: HashMap<String, Row>,
    /// Grows whenever the same row can have other links.
    about: u64,
    drawn: u64,
    ctx: Context,
}

impl Links {
    /// For a program that starts in a directory of the project on this computer.
    pub(crate) fn here(root: &Path, directory: &str, ctx: &Context) -> Self {
        Self::new(Finder::here(root, directory), None, ctx)
    }

    /// For a program in a target. Until its plugin answers only the pairs that a person wrote are
    /// used.
    pub(crate) fn there(
        launcher: &Launcher,
        target: &str,
        directory: Directory,
        ctx: &Context,
    ) -> Self {
        let own = launcher.targets.iter().find(|own| own.saved.id == target);
        let pairs = own.map_or_else(Vec::new, |own| settled(&own.saved.paths, &[]));
        let finder = Finder::there(&launcher.root, &directory, &pairs, None);
        let ask = Ask {
            launcher: launcher.clone(),
            target: target.to_owned(),
            directory,
        };
        Self::new(finder, Some(ask), ctx)
    }

    fn new(finder: Finder, ask: Option<Ask>, ctx: &Context) -> Self {
        let (questions, asked) = mpsc::channel::<Question>();
        let (answer, answers) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(question) = asked.recv() {
                let finder = question.finder;
                let links = find::links(&question.row, &|path| finder.resolve(path));
                let answered = Answer {
                    about: question.about,
                    row: question.row,
                    links: links.into(),
                };
                if answer.send(answered).is_err() {
                    return;
                }
                repaint.request_repaint();
            }
        });
        Self {
            finder: Arc::new(finder),
            ask,
            asking: None,
            questions,
            answers,
            waiting: 0,
            rows: HashMap::new(),
            about: 0,
            drawn: 0,
            ctx: ctx.clone(),
        }
    }

    /// The program runs, so what its target needed was started: the plugin can now look at it.
    pub(crate) fn started(&mut self) {
        let Some(ask) = self.ask.take() else {
            return;
        };
        let (send, known) = mpsc::channel();
        let cancel = Cancel::default();
        let (cancelled, ctx) = (cancel.clone(), self.ctx.clone());
        let tools = workspace::tools_dir();
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let Known { pairs, root } = ask.launcher.paths(&ask.target, &cancelled);
            let finder = Finder::there(&ask.launcher.root, &ask.directory, &pairs, root);
            let _ = send.send(finder);
            ctx.request_repaint();
        });
        self.asking = Some(Asking { known, cancel });
    }

    /// The program ended, and may have made files after it named them.
    pub(crate) fn ended(&mut self) {
        self.about += 1;
    }

    /// Takes what became known since the last frame.
    pub(crate) fn poll(&mut self) {
        if let Some(asking) = &self.asking {
            match asking.known.try_recv() {
                Ok(finder) => {
                    self.finder = Arc::new(finder);
                    self.about += 1;
                    self.asking = None;
                }
                Err(TryRecvError::Disconnected) => self.asking = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        for answer in self.answers.try_iter() {
            self.waiting = self.waiting.saturating_sub(1);
            if let Some(row) = self.rows.get_mut(&answer.row)
                && row.asked == Some(answer.about)
            {
                row.links = Some(answer.links);
            }
        }
        self.drawn += 1;
        if self.rows.len() > MOST_ROWS {
            let last = self.drawn.saturating_sub(2);
            self.rows.retain(|_, row| row.drawn >= last);
        }
    }

    /// The links of a row that is drawn now, as far as they are known.
    pub(crate) fn of(&mut self, row: &str) -> Option<Arc<[Link]>> {
        let row = &row[..row.floor_char_boundary(LONGEST_ROW)];
        // Without a number there is no line.
        if !row.bytes().any(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if !self.rows.contains_key(row) {
            self.rows.insert(row.to_owned(), Row::default());
        }
        let known = self.rows.get_mut(row)?;
        known.drawn = self.drawn;
        // An answer draws the panel again, and then there is room.
        if known.asked != Some(self.about) && self.waiting < MOST_WAITING {
            let question = Question {
                finder: Arc::clone(&self.finder),
                about: self.about,
                row: row.to_owned(),
            };
            if self.questions.send(question).is_ok() {
                self.waiting += 1;
            }
            known.asked = Some(self.about);
        }
        known.links.clone()
    }

    /// The path in the project of an absolute path that the program knows. It need not exist.
    pub(crate) fn project_path(&self, path: &str) -> Option<String> {
        self.finder.map.to_project(path)
    }

    /// What the program calls a file of the project.
    pub(crate) fn target_path(&self, file: &Path) -> Option<String> {
        self.finder.map.to_target(file)
    }

    /// Whether the pairs of paths of the target are still being found out.
    pub(crate) fn is_looking(&self) -> bool {
        self.asking.is_some()
    }

    /// A row that is only a path with a line, such as those of a stack trace, with the path in
    /// the project. Others stay as they are.
    pub(crate) fn here_line(&self, row: &str) -> String {
        let mapped = row.rsplit_once(':').and_then(|(path, line)| {
            line.parse::<usize>().ok()?;
            Some(format!("{}:{line}", self.project_path(path)?))
        });
        mapped.unwrap_or_else(|| row.to_owned())
    }

    /// Whether the file of a link is still there.
    pub(crate) fn leads(&self, link: &Link) -> bool {
        paths::existing(&self.finder.root, &link.file).is_some()
    }
}

#[cfg(test)]
mod tests;
