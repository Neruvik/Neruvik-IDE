//! Keeps the detected configurations up to date with the project.
//!
//! The files are read on another thread, and only after something said that they may have
//! changed: the watcher, the window getting the focus back, or a program ending.

use super::{Chosen, compose, detected, make_targets};
use crate::{App, Context, workspace::RunConfig};
use neruvik_watch::Changes;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// What reading the project gave.
pub(crate) struct Found {
    detected: Vec<RunConfig>,
    make: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Detection {
    running: Option<Receiver<Found>>,
    /// Something changed while the project was being read.
    again: bool,
    /// The frameworks have to be looked for again.
    frameworks: bool,
    /// The person is about to look at the configurations.
    due: bool,
}

impl App {
    /// Reads the project again, soon.
    pub(crate) fn request_detection(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        if self.detection.running.is_some() {
            self.detection.again = true;
            return;
        }
        let root = workspace.root().to_path_buf();
        let plugins = workspace.plugins.clone();
        let disabled = self.preferences.disabled_plugins.clone();
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let found = Found {
                detected: detected(&root, &plugins, &disabled),
                make: make_targets(&root),
            };
            let _ = sender.send(found);
            ctx.request_repaint();
        });
        self.detection.running = Some(receiver);
    }

    pub(crate) fn poll_detection(&mut self, ctx: &Context) {
        self.look_for_frameworks(ctx);
        if std::mem::take(&mut self.detection.due) {
            self.request_detection(ctx);
        }
        let Some(running) = &self.detection.running else {
            return;
        };
        let found = match running.try_recv() {
            Ok(found) => Some(found),
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => return,
        };
        self.detection.running = None;
        if let Some(found) = found {
            self.take_detected(found);
        }
        if std::mem::take(&mut self.detection.again) {
            self.request_detection(ctx);
        }
    }

    /// Reads the project again with the next frame: the person looks at the configurations,
    /// and nothing tells about `vendor`, which `composer install` in a terminal fills.
    pub(crate) fn detect_soon(&mut self) {
        self.detection.due = true;
    }

    fn take_detected(&mut self, found: Found) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        if let Some(editor) = &mut self.run_editor {
            editor.follow(&found.detected, found.make);
        }
        workspace.detected = found.detected;
        self.recompose_runs();
    }

    /// Makes the list again, keeping the chosen configuration chosen.
    pub(crate) fn recompose_runs(&mut self) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let settings = &workspace.settings;
        let runs = compose(
            &settings.run_configurations,
            &workspace.detected,
            &settings.hidden_runs,
        );
        if runs == workspace.runs {
            return;
        }
        let chosen = self
            .wanted_run
            .take()
            .or_else(|| workspace.runs.get(self.task).map(Chosen::of));
        workspace.runs = runs;
        let found = chosen
            .as_ref()
            .and_then(|chosen| chosen.position(&workspace.runs));
        self.task = found.unwrap_or(0);
        self.wanted_run = chosen.filter(|_| found.is_none());
    }

    /// The person picks the configuration to run.
    pub(crate) fn choose_run(&mut self, index: usize) {
        self.task = index;
        self.wanted_run = None;
        self.persist_session();
    }

    /// Reads the project again if the changes are about what it runs.
    pub(crate) fn follow_manifests(&mut self, changes: &Changes, ctx: &Context) {
        let mut paths = changes.entries.keys();
        if changes.rescan || paths.any(|path| super::detect::describes_project(path)) {
            self.request_detection(ctx);
        }
        let mut paths = changes.entries.keys();
        self.detection.frameworks |=
            changes.rescan || paths.any(|path| super::detect::describes_frameworks(path));
    }

    fn look_for_frameworks(&mut self, ctx: &Context) {
        if !self.detection.frameworks {
            return;
        }
        let Some(workspace) = &self.workspace else {
            return;
        };
        // One look at a time: the one in flight may have read the files before the change.
        if workspace.framework_probe.is_some() {
            return;
        }
        self.detection.frameworks = false;
        let probe = self.start_framework_discovery(workspace.root(), ctx);
        if let Some(workspace) = &mut self.workspace {
            workspace.framework_probe = Some(probe);
        }
    }

    pub(crate) fn poll_frameworks(&mut self, ctx: &Context) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(probe) = &workspace.framework_probe else {
            return;
        };
        let found = match probe.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Disconnected) => Vec::new(),
            Err(TryRecvError::Empty) => return,
        };
        workspace.framework_probe = None;
        workspace.plugins = found;
        self.request_detection(ctx);
    }
}

#[cfg(test)]
mod tests;
