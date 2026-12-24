//! The watched directories of a project, and what the system's events say about them.
use neruvik_watch::{Changes, Entry, Skipped};
use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{Config, ErrorKind, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Linux watches directories one by one from a limited supply, so those that are skipped must
/// not be taken. Elsewhere the system watches a whole tree at once.
const ONE_BY_ONE: bool = cfg!(any(target_os = "linux", target_os = "android"));

pub(crate) struct Tree {
    root: PathBuf,
    skipped: Skipped,
    watcher: RecommendedWatcher,
    /// The directories watched one by one, as absolute paths.
    watched: BTreeSet<PathBuf>,
    limited: bool,
    /// The old path of a move whose new one comes in the next event, as on Windows.
    moved_from: Option<PathBuf>,
}

impl Tree {
    /// Watches the project, without the directories to skip.
    ///
    /// # Errors
    /// Fails when the root cannot be watched.
    pub(crate) fn watch(
        root: PathBuf,
        skipped: Skipped,
        events: impl FnMut(notify::Result<Event>) + Send + 'static,
    ) -> notify::Result<Self> {
        let config = Config::default()
            .with_event_kinds(EventKindMask::CORE)
            .with_follow_symlinks(false);
        let mut tree = Self {
            watcher: RecommendedWatcher::new(events, config)?,
            root,
            skipped,
            watched: BTreeSet::new(),
            limited: false,
            moved_from: None,
        };
        let root = tree.root.clone();
        if ONE_BY_ONE {
            tree.watcher.watch(&root, RecursiveMode::NonRecursive)?;
            tree.watched.insert(root.clone());
            tree.enter(&root, &mut Changes::default());
        } else {
            tree.watcher.watch(&root, RecursiveMode::Recursive)?;
        }
        Ok(tree)
    }

    pub(crate) fn limited(&self) -> bool {
        self.limited
    }

    /// The path from the root, unless it is one to say nothing about.
    fn relative(&self, path: &Path) -> Option<PathBuf> {
        let relative = path.strip_prefix(&self.root).ok()?;
        (!relative.as_os_str().is_empty() && !self.skipped.holds(relative))
            .then(|| relative.to_path_buf())
    }

    /// Watches everything below a directory that is watched already, and lists what it has:
    /// it may have been filled before it was watched.
    fn enter(&mut self, directory: &Path, changes: &mut Changes) {
        let mut pending = vec![directory.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
                let path = entry.path();
                let Some(relative) = self.relative(&path) else {
                    continue;
                };
                list(changes, relative);
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) && self.add(&path) {
                    pending.push(path);
                }
            }
        }
    }

    /// Watches one directory; false when it is not watched now.
    fn add(&mut self, directory: &Path) -> bool {
        match self.watcher.watch(directory, RecursiveMode::NonRecursive) {
            Ok(()) => {
                self.watched.insert(directory.to_path_buf());
                true
            }
            Err(error) => {
                self.limited |= matches!(error.kind, ErrorKind::MaxFilesWatch);
                false
            }
        }
    }

    /// Stops watching a directory that is no longer at this path, with all below it: the
    /// system would go on reporting it under the old path.
    fn leave(&mut self, directory: &Path) {
        let gone: Vec<PathBuf> = self
            .watched
            .range(directory.to_path_buf()..)
            .take_while(|path| path.starts_with(directory))
            .cloned()
            .collect();
        for path in gone {
            let _ = self.watcher.unwatch(&path);
            self.watched.remove(&path);
        }
    }

    /// Adds what an event says to the changes; false when it says nothing of interest.
    pub(crate) fn note(&mut self, event: notify::Result<Event>, changes: &mut Changes) -> bool {
        let Ok(event) = event else {
            changes.rescan = true;
            return true;
        };
        let mut noted = event.need_rescan();
        changes.rescan |= noted;
        self.note_move(&event, changes);
        let placed = matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        );
        for path in &event.paths {
            let Some(relative) = self.relative(path) else {
                continue;
            };
            noted = true;
            list(changes, relative);
            if ONE_BY_ONE && placed {
                self.leave(path);
                if is_directory(path) && self.add(path) {
                    self.enter(path, changes);
                }
            }
        }
        noted
    }

    /// Remembers a move that the system tells both paths of.
    fn note_move(&mut self, event: &Event, changes: &mut Changes) {
        let from = self.moved_from.take();
        let (from, to) = match (&event.kind, event.paths.as_slice()) {
            (EventKind::Modify(ModifyKind::Name(RenameMode::Both)), [from, to]) => (from, to),
            (EventKind::Modify(ModifyKind::Name(RenameMode::From)), [path]) => {
                self.moved_from = Some(path.clone());
                return;
            }
            (EventKind::Modify(ModifyKind::Name(RenameMode::To)), [to]) => match &from {
                Some(from) if !ONE_BY_ONE => (from, to),
                _ => return,
            },
            _ => return,
        };
        if let (Some(from), Some(to)) = (self.relative(from), self.relative(to)) {
            changes.moved.push((from, to));
        }
    }

    /// Says what is now at each of the paths. Paths that are not Unicode cannot be told.
    pub(crate) fn settle(&self, changes: &mut Changes) {
        changes.limited = self.limited;
        let listed = changes.entries.len() + changes.moved.len();
        changes.entries.retain(|path, _| path.to_str().is_some());
        changes
            .moved
            .retain(|(from, to)| from.to_str().is_some() && to.to_str().is_some());
        changes.rescan |= changes.entries.len() + changes.moved.len() < listed;
        for (path, entry) in &mut changes.entries {
            *entry = match fs::symlink_metadata(self.root.join(path)) {
                Ok(metadata) if metadata.is_dir() => Entry::Directory,
                Ok(metadata) if metadata.is_file() => Entry::File,
                _ => Entry::Gone,
            };
        }
    }
}

/// Lists a path; [`Tree::settle`] finds out what is there.
fn list(changes: &mut Changes, path: PathBuf) {
    changes.entries.insert(path, Entry::Gone);
}

fn is_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}
