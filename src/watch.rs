//! Following what other programs do to the files of the project.
//!
//! The `neruvik.watch` plugin watches the disk in a process of its own and says which files
//! changed. Here the project tree, the Git status and the open tabs catch up with it.

mod bar;
mod tabs;

pub(crate) use tabs::Outside;

use crate::{App, Context, Workspace, elasticsearch};
use neruvik::HIDDEN_DIRECTORIES;
use neruvik_plugin_host::{Client, Effect, Error, Host, RequestOptions};
use neruvik_watch::{Changes, Entry, NEXT, START, Skipped, Start, Started};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// The project is not read again more often than this while files keep changing.
const PAUSE: Duration = Duration::from_secs(1);
/// How many times a worker that crashed starts again on its own in one project.
const RESTARTS: u32 = 3;
/// Reading the directories of a large project from a slow disk takes a while.
const START_WAIT: Duration = Duration::from_mins(2);
/// A question stays open until something changes.
const NEXT_WAIT: Duration = Duration::from_hours(24);

/// The plugin of this distribution. Tests watch nothing unless they ask for it.
pub(crate) fn host() -> Host {
    crate::native_plugins::bundled(crate::native_plugins::watch_registration(), true)
}

/// The plugin installed in this trusted directory.
#[cfg(test)]
pub(crate) fn host_at(directory: PathBuf) -> Host {
    Host::installed_bundled_at(crate::native_plugins::watch_registration(), directory)
}

enum Told {
    Started(Started),
    Changes(Changes),
    Failed(Error),
}

/// What has to be read again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Refresh {
    /// The Git status, because files changed in place.
    Status,
    /// The project tree, and the Git status with it.
    Tree,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Starting,
    Watching {
        limited: bool,
    },
    Failed(Error),
}

pub(crate) struct Watch {
    /// Tells the watches of one worker apart.
    number: u64,
    told: Option<Receiver<Told>>,
    state: State,
    restarts: u32,
    /// Changes may have been missed since the last watch: look at everything.
    missed: bool,
    /// What changed and was not compared with the project tree yet.
    changed: BTreeMap<PathBuf, Entry>,
    /// Open files to look at once they are no longer being saved.
    waiting: BTreeSet<PathBuf>,
    refresh: Option<Refresh>,
    refreshed: Option<Instant>,
    /// Whether the window had the focus.
    focused: bool,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            number: 0,
            told: None,
            state: State::default(),
            restarts: 0,
            missed: false,
            changed: BTreeMap::new(),
            waiting: BTreeSet::new(),
            refresh: None,
            refreshed: None,
            focused: true,
        }
    }
}

/// What is not watched: the directories no listing enters, `.git` and `.neruvik` among them, and
/// what the person excluded.
fn skipped(workspace: &Workspace) -> Skipped {
    Skipped {
        names: HIDDEN_DIRECTORIES.map(str::to_owned).to_vec(),
        exclusions: workspace.settings.exclusions(),
    }
}

/// Starts a watch and passes on what the worker tells, until nobody listens.
fn follow(client: &Client, start: &Start, tell: &Sender<Told>, ctx: &Context) {
    let locale = rust_i18n::locale();
    let options = |timeout| RequestOptions {
        locale: &locale,
        timeout,
        effect: Effect::ReadOnly,
    };
    let send = |told| {
        let heard = tell.send(told).is_ok();
        ctx.request_repaint();
        heard
    };
    let started = loop {
        match client.invoke(START, start, options(START_WAIT)) {
            // The worker of the project before is still going away.
            Err(Error::Stopping) => std::thread::sleep(Duration::from_millis(50)),
            started => break started,
        }
    };
    let mut next = match started {
        Ok(started) => Ok(send(Told::Started(started))),
        Err(error) => Err(error),
    };
    // Goes on for as long as somebody hears it.
    while let Ok(true) = next {
        next = match client.invoke::<Changes>(NEXT, &start.watch, options(NEXT_WAIT)) {
            Ok(changes) => Ok(!changes.ended && send(Told::Changes(changes))),
            Err(Error::Timeout) => Ok(true),
            Err(error) => Err(error),
        };
    }
    if let Err(error) = next {
        send(Told::Failed(error));
    }
}

impl Workspace {
    /// Whether the project tree does not show what is at this path now.
    fn outdated(&self, path: &Path, entry: Entry) -> bool {
        let file = self
            .files
            .binary_search_by(|file| file.as_path().cmp(path))
            .is_ok();
        let directory = self.tree.has_directory(path);
        match entry {
            Entry::File => !file,
            Entry::Directory => !directory,
            Entry::Gone => file || directory,
        }
    }
}

impl App {
    /// Watches the open project, instead of what was watched before.
    pub(crate) fn start_watch(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        self.watch.number += 1;
        let start = Start {
            watch: self.watch.number,
            root: workspace.root().to_path_buf(),
            skipped: skipped(workspace),
        };
        let (tell, told) = mpsc::channel();
        self.watch.told = Some(told);
        self.watch.state = State::Starting;
        let (client, ctx) = (self.watch_host.client(), ctx.clone());
        std::thread::spawn(move || follow(&client, &start, &tell, &ctx));
    }

    fn restart_watch(&mut self, ctx: &Context) {
        self.watch_host.restart();
        self.watch.missed = true;
        self.start_watch(ctx);
    }

    /// Catches up with the disk: takes what the worker told, and looks at the open files when
    /// the window gets the focus back, because not every file system tells about changes.
    pub(crate) fn poll_watch(&mut self, ctx: &Context) {
        if self.workspace.is_none() {
            return;
        }
        while let Some(told) = self
            .watch
            .told
            .as_ref()
            .and_then(|told| told.try_recv().ok())
        {
            match told {
                Told::Started(started) => self.watch_started(started, ctx),
                Told::Changes(changes) => self.take_changes(changes, ctx),
                Told::Failed(error) => self.watch_failed(error, ctx),
            }
        }
        let focused = ctx.input(|input| input.focused);
        if focused && !std::mem::replace(&mut self.watch.focused, focused) {
            self.check_all_tabs(ctx);
            // `vendor` is not watched, and `composer install` may have filled it.
            self.request_detection(ctx);
        }
        self.watch.focused = focused;
        let waiting = std::mem::take(&mut self.watch.waiting);
        if !waiting.is_empty() {
            self.check_tabs(ctx, |path| waiting.contains(path));
        }
        self.refresh_changed(ctx);
    }

    fn watch_started(&mut self, started: Started, ctx: &Context) {
        self.note_limit(started.limited);
        if std::mem::take(&mut self.watch.missed) {
            self.watch.refresh = Some(Refresh::Tree);
            self.check_all_tabs(ctx);
        }
    }

    fn note_limit(&mut self, limited: bool) {
        let state = State::Watching { limited };
        if limited && self.watch.state != state {
            self.status = t!("watch.limited").into_owned();
        }
        self.watch.state = state;
    }

    fn watch_failed(&mut self, error: Error, ctx: &Context) {
        self.watch.told = None;
        let crashed = matches!(error, Error::Failed | Error::Timeout);
        if crashed && self.watch.restarts < RESTARTS {
            self.watch.restarts += 1;
            self.restart_watch(ctx);
            return;
        }
        if crashed {
            self.status = t!("watch.failed").into_owned();
        }
        self.watch.state = State::Failed(error);
    }

    fn take_changes(&mut self, changes: Changes, ctx: &Context) {
        self.note_limit(changes.limited);
        self.follow_moves(&changes.moved);
        self.follow_manifests(&changes, ctx);
        if changes.rescan {
            self.watch.refresh = Some(Refresh::Tree);
            self.check_all_tabs(ctx);
        } else {
            let entries = &changes.entries;
            // What is gone may be a directory with everything in it.
            self.check_tabs(ctx, |path| {
                path.ancestors().any(|above| {
                    entries
                        .get(above)
                        .is_some_and(|entry| above == path || *entry == Entry::Gone)
                })
            });
        }
        self.watch.changed.extend(changes.entries);
    }

    /// Reads the tree again when something appeared or went away, and only the Git status when
    /// files changed in place.
    fn refresh_changed(&mut self, ctx: &Context) {
        let (Some(workspace), watch) = (&mut self.workspace, &mut self.watch) else {
            return;
        };
        if workspace.indexing.is_some() {
            return;
        }
        for (path, entry) in std::mem::take(&mut watch.changed) {
            let refresh = if workspace.outdated(&path, entry) {
                Refresh::Tree
            } else {
                Refresh::Status
            };
            watch.refresh = watch.refresh.max(Some(refresh));
        }
        let Some(refresh) = watch.refresh else {
            return;
        };
        if let Some(last) = watch.refreshed {
            let rest = PAUSE.saturating_sub(last.elapsed());
            if !rest.is_zero() {
                ctx.request_repaint_after(rest);
                return;
            }
        }
        watch.refreshed = Some(Instant::now());
        watch.refresh = None;
        if refresh == Refresh::Tree {
            // The rest follows once the tree is there.
            workspace.refresh(ctx);
        } else {
            self.git.wanted = true;
            self.make = None;
            self.http.collection = None;
        }
    }

    /// The plugin's line in the Plugins panel. It belongs to the editor, so there is no switch.
    pub(crate) fn watch_status(&mut self, ui: &mut egui::Ui) {
        if self.workspace.is_none() {
            return;
        }
        ui.label(egui::RichText::new(t!("watch.name")).strong());
        ui.label(match &self.watch.state {
            State::Starting => t!("watch.starting").into_owned(),
            State::Watching { limited: false } => t!("watch.running").into_owned(),
            State::Watching { limited: true } => t!("watch.limited").into_owned(),
            State::Failed(error) => failure(error.clone()),
        });
        if matches!(self.watch.state, State::Failed(_)) && ui.button(t!("watch.restart")).clicked()
        {
            self.watch.restarts = 0;
            self.restart_watch(&ui.ctx().clone());
        }
        ui.separator();
    }
}

fn failure(error: Error) -> String {
    match error {
        Error::Missing | Error::Installation | Error::Incompatible => {
            t!("watch.missing").into_owned()
        }
        Error::Backend(_) | Error::Manifest(_) => elasticsearch::plugin_error(error),
        _ => t!("watch.failed").into_owned(),
    }
}

#[cfg(test)]
mod tests;
