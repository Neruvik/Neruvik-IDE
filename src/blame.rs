//! Git blame in the editor's gutter: who last changed each line, and in which commit.
//!
//! `git blame --porcelain` runs on a worker thread for the active file, once the file has no
//! unsaved changes (the lines of the text would no longer match the lines git saw). The
//! editor draws the result next to the line numbers and shows a card for the commit when the
//! pointer rests on a line.

use std::{collections::HashMap, path::PathBuf, sync::mpsc};

use crate::{App, Context, Document, git, tools};

/// A commit that changed lines of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub author: String,
    /// Seconds since the epoch.
    pub time: i64,
    pub summary: String,
}

impl Commit {
    /// Lines that are not committed yet are blamed on an all-zero hash.
    pub fn uncommitted(&self) -> bool {
        self.hash.bytes().all(|byte| byte == b'0')
    }

    pub fn short(&self) -> &str {
        self.hash.get(..7).unwrap_or(&self.hash)
    }

    /// The author's initials, for the card.
    pub fn initials(&self) -> String {
        self.author
            .split_whitespace()
            .filter_map(|word| word.chars().next())
            .take(2)
            .flat_map(char::to_uppercase)
            .collect()
    }
}

/// The commit of every line of a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blame {
    commits: Vec<Commit>,
    /// For each line of the file, the index in `commits`.
    lines: Vec<usize>,
}

impl Blame {
    /// The commit that last changed the line, counted from zero.
    pub fn commit(&self, line: usize) -> Option<&Commit> {
        self.commits.get(*self.lines.get(line)?)
    }

    /// Whether the line is the first of a run of lines from one commit.
    pub fn starts_run(&self, line: usize) -> bool {
        line == 0 || self.lines.get(line) != self.lines.get(line - 1)
    }

    /// Parse the output of `git blame --porcelain`.
    pub fn parse(output: &str) -> Result<Self, String> {
        let mut blame = Self::default();
        let mut index_of: HashMap<&str, usize> = HashMap::new();
        let mut current: Option<usize> = None;
        for line in output.lines() {
            if line.starts_with('\t') {
                // The text of the line ends the entry.
                if let Some(commit) = current.take() {
                    blame.lines.push(commit);
                }
            } else if let Some(commit) = current {
                let Some((key, value)) = line.split_once(' ') else {
                    continue;
                };
                let entry = &mut blame.commits[commit];
                match key {
                    "author" => value.clone_into(&mut entry.author),
                    "author-time" => entry.time = value.parse().unwrap_or(0),
                    "summary" => value.clone_into(&mut entry.summary),
                    _ => {}
                }
            } else {
                let hash = line.split(' ').next().unwrap_or_default();
                if hash.len() < 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(t!("blame.error.unexpected", line = line).into_owned());
                }
                let index = *index_of.entry(hash).or_insert_with(|| {
                    blame.commits.push(Commit {
                        hash: hash.to_owned(),
                        author: String::new(),
                        time: 0,
                        summary: String::new(),
                    });
                    blame.commits.len() - 1
                });
                current = Some(index);
            }
        }
        Ok(blame)
    }
}

/// What the gutter shows for the files in front of the panes.
#[derive(Default)]
pub struct State {
    /// The toggle: annotations are shown and kept up to date.
    pub on: bool,
    loaded: HashMap<PathBuf, Loaded>,
    job: Option<Job>,
    /// The file and version git could not blame, so that it is not asked again every frame.
    failed: HashMap<PathBuf, (u64, u64)>,
}

struct Loaded {
    /// The tab's text and file generation the blame was taken for.
    version: (u64, u64),
    blame: Blame,
}

struct Job {
    path: PathBuf,
    version: (u64, u64),
    receiver: mpsc::Receiver<Result<Blame, String>>,
}

impl State {
    /// The blame to draw for a file, when it is current.
    pub fn for_file(&self, path: &std::path::Path) -> Option<&Blame> {
        self.loaded.get(path).map(|loaded| &loaded.blame)
    }

    /// Whether git was asked about this version of a file already, whatever it answered.
    fn settled(&self, path: &std::path::Path, version: (u64, u64)) -> bool {
        self.loaded
            .get(path)
            .is_some_and(|loaded| loaded.version == version)
            || self.failed.get(path) == Some(&version)
    }
}

impl App {
    /// Turn the annotations on or off for every file.
    pub(super) fn toggle_blame(&mut self) {
        self.blame.on = !self.blame.on;
        if !self.blame.on {
            self.blame.loaded.clear();
            self.blame.job = None;
        }
    }

    /// Keep the blame of the files in front of the panes current: start the worker when one is
    /// clean and has none for its text, the active one first, and store what it found.
    pub(super) fn poll_blame(&mut self, ctx: &Context) {
        if !self.blame.on {
            return;
        }
        if let Some(job) = &self.blame.job {
            match job.receiver.try_recv() {
                Ok(result) => {
                    let (path, version) = (job.path.clone(), job.version);
                    self.blame.job = None;
                    match result {
                        Ok(blame) => {
                            self.blame.loaded.insert(path, Loaded { version, blame });
                        }
                        Err(error) => {
                            self.blame.loaded.remove(&path);
                            self.blame.failed.insert(path, version);
                            self.status = t!("blame.error", error = error).into_owned();
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.blame.job = None,
            }
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        if self.git.status.is_none() {
            return;
        }
        let active = self.active.and_then(|index| self.tabs.get(index));
        let panes = &self.panes;
        let beside = self.tabs.iter().filter(|tab| panes.shows(&tab.relative));
        let shown: Vec<_> = active.into_iter().chain(beside).collect();
        let is_shown = |path: &PathBuf| shown.iter().any(|tab| tab.relative == *path);
        self.blame.loaded.retain(|path, _| is_shown(path));
        self.blame.failed.retain(|path, _| is_shown(path));
        let version = |tab: &Document| (tab.changes, tab.disk_generation);
        let Some(tab) = shown.into_iter().find(|tab| {
            !tab.dirty()
                && !tab.external()
                && tab.editable()
                && !self.blame.settled(&tab.relative, version(tab))
        }) else {
            return;
        };
        let (path, version) = (tab.relative.clone(), version(tab));
        let (sender, receiver) = mpsc::channel();
        let (worker_path, ctx) = (path.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = git::blame(&root, &worker_path).and_then(|out| Blame::parse(&out));
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.blame.job = Some(Job {
            path,
            version,
            receiver,
        });
    }

    /// Open the commit that a gutter annotation shows.
    pub(super) fn show_blamed_commit(&mut self, hash: &str, ctx: &Context) {
        if hash.bytes().all(|byte| byte == b'0') {
            self.status = t!("blame.uncommitted.status").into_owned();
            return;
        }
        self.show_commit(hash, ctx);
        self.show_tool(tools::Tool::Commit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1 1 2
author Anna Nowak
author-mail <anna@example.invalid>
author-time 1700000000
author-tz +0100
committer Anna Nowak
summary First version
filename a.rs
\tfn a() {
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 2 2
\t    one();
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb 3 3 1
author Jan Kowalski
author-time 1710000000
summary Add \"two\"
filename a.rs
\t    two();
0000000000000000000000000000000000000000 4 4 1
author Not Committed Yet
author-time 1720000000
summary Version of a.rs from a.rs
filename a.rs
\t}
";

    #[test]
    fn porcelain_gives_the_commit_of_each_line() {
        let blame = Blame::parse(SAMPLE).expect("parses");
        assert_eq!(blame.lines.len(), 4);
        let anna = blame.commit(0).expect("line 1");
        assert_eq!(
            (anna.author.as_str(), anna.time, anna.summary.as_str()),
            ("Anna Nowak", 1_700_000_000, "First version")
        );
        assert_eq!(blame.commit(1), blame.commit(0));
        assert_eq!(blame.commit(2).expect("line 3").author, "Jan Kowalski");
        assert!(blame.commit(3).expect("line 4").uncommitted());
        assert!(blame.commit(4).is_none());
    }

    #[test]
    fn a_run_of_one_commit_starts_once() {
        let blame = Blame::parse(SAMPLE).expect("parses");
        let starts: Vec<_> = (0..4).map(|line| blame.starts_run(line)).collect();
        assert_eq!(starts, [true, false, true, true]);
    }

    #[test]
    fn the_card_shows_initials_and_a_short_hash() {
        let blame = Blame::parse(SAMPLE).expect("parses");
        let commit = blame.commit(2).expect("line 3");
        assert_eq!(
            (commit.initials().as_str(), commit.short()),
            ("JK", "bbbbbbb")
        );
    }

    #[test]
    fn output_that_is_not_porcelain_is_an_error() {
        assert!(Blame::parse("fatal: not a git repository").is_err());
    }
}
