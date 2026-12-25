mod catalog;
mod sdk;
mod store;
mod targets;
#[cfg(test)]
pub(crate) mod tests;
mod transfer;
mod view;
mod worker;

use self::catalog::NativeKind;
use self::sdk::ActiveSdk;
use self::store::Snapshot;
use self::transfer::{Prepared, Runtime};
use self::worker::{Event, Task};
use crate::{App, Workspace};
use egui::{Context, Ui};
use neruvik_plugin_host::Host;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) struct Marketplace {
    submit: Option<SyncSender<Task>>,
    events: Option<Receiver<Event>>,
    project: Option<PathBuf>,
    displayed_project: Option<PathBuf>,
    snapshot: Snapshot,
    ready: bool,
    notice: String,
    updates: BTreeMap<String, semver::Version>,
    view: view::View,
    vsix: Option<catalog::Release>,
    native: Option<Prepared>,
    databases: BTreeMap<String, Prepared>,
    sdk: BTreeMap<String, ActiveSdk>,
    ticket: u64,
    pending_activation: Option<u64>,
}

impl Marketplace {
    pub(super) fn report_vsix_failure(&mut self, message: &str) {
        if self.vsix.take().is_some() {
            self.notice = message.to_owned();
        }
    }

    pub(super) fn new(preferences: Option<&Path>, ctx: &Context) -> Self {
        let directory = preferences.map(|path| path.with_file_name("marketplace"));
        let (submit, events) = directory.map_or((None, None), |directory| {
            let (submit, events) = worker::start(directory, ctx.clone());
            (Some(submit), Some(events))
        });
        Self {
            submit,
            events,
            project: None,
            displayed_project: None,
            snapshot: Snapshot::default(),
            ready: false,
            notice: String::new(),
            updates: BTreeMap::new(),
            view: view::View::default(),
            vsix: None,
            native: None,
            databases: BTreeMap::new(),
            sdk: BTreeMap::new(),
            ticket: 0,
            pending_activation: None,
        }
    }

    fn send(&mut self, task: Task) -> bool {
        if self
            .submit
            .as_ref()
            .is_some_and(|submit| submit.try_send(task).is_ok())
        {
            return true;
        }
        self.notice = t!("marketplace.error.busy").into_owned();
        false
    }

    /// Starts an installed plugin that the person allowed to run.
    fn activate(&mut self, project: PathBuf, package: Box<store::Package>) {
        self.ticket = self.ticket.wrapping_add(1);
        let ticket = self.ticket;
        if self.send(Task::Activate(project, package, ticket)) {
            self.pending_activation = Some(ticket);
        }
    }

    fn show(&mut self, ui: &mut Ui, current: Option<&Path>) -> Option<view::Action> {
        ui.separator();
        ui.strong(t!("marketplace.title"));
        if self.submit.is_none() {
            ui.label(t!("marketplace.unavailable"));
            return None;
        }
        if !self.notice.is_empty() {
            ui.label(&self.notice);
        }
        if current == self.displayed_project.as_deref() && !self.updates.is_empty() {
            ui.label(t!("marketplace.update_notice", count = self.updates.len()));
        }
        if !self.ready {
            ui.spinner();
            return None;
        }
        let installed = if current == self.displayed_project.as_deref() {
            self.snapshot.installed.as_slice()
        } else {
            &[]
        };
        let bundled = self
            .native
            .iter()
            .chain(self.databases.values())
            .map(|active| (active.release.id.as_str(), active.release.sha256.as_str()))
            .collect();
        self.view.show(
            ui,
            &self.snapshot,
            installed,
            current,
            &mut view::ActivePlugins {
                vsix: self.vsix.as_ref().map(|release| release.sha256.as_str()),
                bundled,
                sdk: &mut self.sdk,
            },
        )
    }
}

impl App {
    pub(super) fn poll_marketplace(&mut self, ctx: &Context) {
        if self.marketplace.submit.is_none() {
            return;
        }
        let project = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root().to_owned());
        if self.marketplace.project != project
            && self.marketplace.send(Task::Project(project.clone()))
        {
            self.marketplace.project.clone_from(&project);
        }
        while let Some(event) = self
            .marketplace
            .events
            .as_ref()
            .and_then(|inbox| inbox.try_recv().ok())
        {
            match event {
                Event::Snapshot(root, state) => {
                    if root == project {
                        let updates: BTreeMap<_, _> = state
                            .updates()
                            .into_iter()
                            .map(|(id, version)| (id.to_owned(), version.clone()))
                            .collect();
                        if !updates.is_empty() && updates != self.marketplace.updates {
                            self.status =
                                t!("marketplace.update_notice", count = updates.len()).into_owned();
                        }
                        self.marketplace.updates = updates;
                        for kind in neruvik_database::Kind::ENGINES {
                            let id = kind.plugin_id();
                            let disabled = state
                                .installed
                                .iter()
                                .any(|entry| entry.package.release.id == id && entry.disabled);
                            let disabled_in_project = self.plugin_disabled_in_project(id);
                            let enabled = crate::database::plugin::enabled(kind)
                                || self.marketplace.databases.contains_key(id);
                            self.db
                                .enable_engine(kind, enabled && !disabled && !disabled_in_project);
                        }
                    }
                    self.marketplace.ready = true;
                    self.marketplace.displayed_project = root;
                    self.marketplace.snapshot = state;
                }
                Event::Error(error) => {
                    if self.run_editor.is_some() {
                        // Plugins are installed from the tab with run targets too.
                        self.status.clone_from(&error);
                    }
                    self.marketplace.notice = error;
                }
                Event::Installed => {
                    self.marketplace.notice = t!("marketplace.installed_notice").into_owned();
                }
                Event::Prepared(root, package, ticket)
                    if project.as_ref() == Some(&root)
                        && self.marketplace.pending_activation == Some(ticket) =>
                {
                    self.marketplace.pending_activation = None;
                    self.activate_marketplace(&root, *package, ctx);
                }
                Event::Prepared(..) => {}
            }
        }
        if self.marketplace.vsix.is_some() && !self.extensions.active() {
            self.marketplace.vsix = None;
        }
        self.marketplace.sdk.retain(|_, active| !active.stopped());
        self.sync_target_plugins();
    }

    pub(super) fn marketplace_panel(&mut self, ui: &mut Ui) {
        let root = self.workspace.as_ref().map(Workspace::root);
        match self.marketplace.show(ui, root) {
            Some(view::Action::Task(task)) => {
                self.marketplace.send(task);
            }
            Some(view::Action::Activate(project, package)) => {
                self.marketplace.activate(project, package);
            }
            Some(view::Action::Stop(plugin)) => self.stop_marketplace(&plugin),
            Some(view::Action::Change(task, plugin)) => {
                self.stop_marketplace(&plugin);
                self.marketplace.send(task);
            }
            None => {}
        }
    }

    fn activate_marketplace(&mut self, root: &Path, package: Prepared, ctx: &Context) {
        let result = match &package.runtime {
            Runtime::Vsix(extension) => {
                self.stop_marketplace_vsix();
                if let Err(message) =
                    self.extensions
                        .activate(root, extension, Some(package.directory), ctx)
                {
                    self.marketplace.notice = message;
                    return;
                }
                self.marketplace.vsix = Some(package.release);
                Ok(())
            }
            Runtime::Native(kind, registration) => {
                let host = Host::installed_bundled_at(
                    registration.clone(),
                    package.directory.path().to_owned(),
                );
                self.activate_marketplace_native(*kind, host, package)
            }
        };
        self.marketplace.notice = result.err().unwrap_or_default();
    }

    fn activate_marketplace_native(
        &mut self,
        kind: NativeKind,
        host: Host,
        package: Prepared,
    ) -> Result<(), String> {
        match kind {
            NativeKind::Elastic => {
                if !self.preferences.elasticsearch_enabled {
                    return Err(t!("marketplace.error.enable_elastic").into_owned());
                }
                self.close_elastic_views();
                self.restore_bundled_elastic();
                let mut previous = std::mem::replace(&mut self.elastic_host, host);
                previous.stop();
                std::thread::spawn(move || drop(previous));
                self.marketplace.native = Some(package);
            }
            NativeKind::Database(kind) => {
                let id = kind.plugin_id().to_owned();
                if self.plugin_disabled_in_project(&id) {
                    return Err(
                        t!("database.error.engine_disabled", driver = kind.title()).into_owned()
                    );
                }
                let mut previous = self.db.replace_engine(kind, host);
                previous.stop();
                let old = self.marketplace.databases.insert(id, package);
                std::thread::spawn(move || {
                    drop(previous);
                    drop(old);
                });
            }
            NativeKind::Sdk => {
                let id = package.release.id.clone();
                if let Some(previous) = self.marketplace.sdk.remove(&id) {
                    previous.retire();
                }
                let root = self.workspace.as_ref().map(Workspace::root);
                let active = ActiveSdk::start(host, package, root.unwrap_or(Path::new("")))
                    .map_err(|error| transfer::native_error(&error))?;
                self.marketplace.sdk.insert(id, active);
            }
        }
        Ok(())
    }

    fn plugin_disabled_in_project(&self, id: &str) -> bool {
        self.workspace.as_ref().is_some_and(|workspace| {
            workspace
                .settings
                .disabled_plugins
                .iter()
                .any(|entry| entry == id)
        })
    }

    fn stop_marketplace(&mut self, plugin: &str) {
        self.marketplace.pending_activation = None;
        if let Some(kind) = neruvik_database::Kind::from_plugin(plugin) {
            self.restore_database(kind);
        }
        if let Some(active) = self.marketplace.sdk.get_mut(plugin) {
            active.stop();
        }
        if self
            .marketplace
            .vsix
            .as_ref()
            .is_some_and(|release| release.id == plugin)
        {
            self.extensions.stop();
            self.marketplace.vsix = None;
        }
        if self
            .marketplace
            .native
            .as_ref()
            .is_some_and(|active| active.release.id == plugin)
        {
            self.close_elastic_views();
            self.restore_bundled_elastic();
        }
    }

    fn restore_database(&mut self, kind: neruvik_database::Kind) {
        if let Some(active) = self.marketplace.databases.remove(kind.plugin_id()) {
            let mut host = self
                .db
                .replace_engine(kind, crate::database::plugin::bundled(kind));
            host.stop();
            std::thread::spawn(move || {
                drop(host);
                drop(active);
            });
        }
    }

    pub(super) fn reset_marketplace_project(&mut self) {
        self.marketplace.updates.clear();
        for (_, active) in std::mem::take(&mut self.marketplace.sdk) {
            active.retire();
        }
        for kind in neruvik_database::Kind::ENGINES {
            self.restore_database(kind);
        }
        self.stop_marketplace_vsix();
        self.restore_bundled_elastic();
    }

    pub(super) fn stop_marketplace_vsix(&mut self) {
        self.marketplace.pending_activation = None;
        if self.marketplace.vsix.is_some() {
            self.extensions.stop();
            self.marketplace.vsix = None;
        }
    }

    fn restore_bundled_elastic(&mut self) {
        if let Some(active) = self.marketplace.native.take() {
            let mut host = std::mem::replace(
                &mut self.elastic_host,
                crate::native_plugins::bundled(
                    neruvik_plugin_host::BundledPlugin::elastic(),
                    self.preferences.elasticsearch_enabled,
                ),
            );
            host.stop();
            std::thread::spawn(move || {
                drop(host);
                drop(active);
            });
        }
    }
}
