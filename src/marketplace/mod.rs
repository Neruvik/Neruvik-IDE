mod catalog;
mod sdk;
mod store;
mod targets;
#[cfg(test)]
pub(crate) mod tests;
mod transfer;
mod view;
mod worker;

use self::catalog::{Format, NativeKind};
use self::sdk::ActiveSdk;
use self::store::{Installation, Package, Permit, Snapshot};
use self::transfer::{Prepared, Runtime};
use self::worker::{Event, Task};
use crate::{App, Workspace};
use egui::Context;
use neruvik_plugin_host::Host;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) struct Marketplace {
    submit: Option<SyncSender<Task>>,
    events: Option<Receiver<Event>>,
    snapshot: Snapshot,
    ready: bool,
    /// What went wrong last, for the page with plugins.
    notice: String,
    updates: BTreeMap<String, semver::Version>,
    view: view::View,
    vsix: Option<catalog::Release>,
    native: Option<Prepared>,
    databases: BTreeMap<String, Prepared>,
    sdk: BTreeMap<String, ActiveSdk>,
    ticket: u64,
    /// The plugins that are being prepared to run, with the ticket of the attempt.
    pending: BTreeMap<String, u64>,
    /// Why plugins that are on do not run. They wait until the person tries again.
    failed: BTreeMap<String, String>,
    /// The plugins that the person stopped until they start them, or open a project.
    stopped: BTreeSet<String>,
}

/// Work for the catalogs and packages, which other modules only pass on.
pub(crate) struct Request(Task);

/// What an installed plugin does now.
enum Activity<'a> {
    /// No project is open, so nothing runs.
    NoProject,
    Off,
    Waiting,
    Starting,
    Running,
    Stopped,
    Failed(&'a str),
}

impl Marketplace {
    pub(super) fn report_vsix_failure(&mut self, message: &str) {
        if let Some(release) = self.vsix.take() {
            self.failed.insert(release.id, message.to_owned());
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
            pending: BTreeMap::new(),
            failed: BTreeMap::new(),
            stopped: BTreeSet::new(),
        }
    }

    fn try_send(&self, task: Task) -> bool {
        self.submit
            .as_ref()
            .is_some_and(|submit| submit.try_send(task).is_ok())
    }

    fn send(&mut self, task: Task) {
        self.notice = if self.try_send(task) {
            String::new()
        } else {
            t!("marketplace.error.busy").into_owned()
        };
    }

    fn installed(&self, id: &str) -> Option<&Installation> {
        self.snapshot
            .installed
            .iter()
            .find(|entry| entry.package.release.id == id)
    }

    /// Whether a plugin of this ID comes from a catalog.
    pub(crate) fn has_installed(&self, id: &str) -> bool {
        self.installed(id).is_some()
    }

    /// The SHA-256 of the package that runs under this ID.
    fn running(&self, id: &str) -> Option<&str> {
        let vsix = self.vsix.iter();
        let native = self.native.iter().map(|active| &active.release);
        let databases = self.databases.values().map(|active| &active.release);
        let sdk = self.sdk.values().map(|active| &active.package.release);
        vsix.chain(native)
            .chain(databases)
            .chain(sdk)
            .find(|release| release.id == id)
            .map(|release| release.sha256.as_str())
    }

    fn activity(&self, entry: &Installation, project: Option<&Path>) -> Activity<'_> {
        let release = &entry.package.release;
        match entry.permit() {
            Permit::Waiting => Activity::Waiting,
            Permit::Off => Activity::Off,
            Permit::On if project.is_none() => Activity::NoProject,
            Permit::On => {
                if let Some(error) = self.failed.get(&release.id) {
                    Activity::Failed(error)
                } else if self.stopped.contains(&release.id) {
                    Activity::Stopped
                } else if self.running(&release.id) == Some(&release.sha256) {
                    Activity::Running
                } else {
                    Activity::Starting
                }
            }
        }
    }

    /// What went wrong last.
    pub(crate) fn notice(&self) -> Option<&str> {
        Some(self.notice.as_str()).filter(|notice| !notice.is_empty())
    }

    /// Whether the person was not asked yet if this version may run.
    pub(crate) fn waits(&self, id: &str) -> bool {
        self.installed(id)
            .is_some_and(|entry| entry.permit() == Permit::Waiting)
    }

    pub(crate) fn disable(&mut self, id: &str) {
        self.forgive(id);
        self.send(Task::Disable(id.to_owned()));
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.forgive(id);
        self.send(Task::Remove(id.to_owned()));
    }

    /// Passes on what the person asked for in a view of this module.
    pub(crate) fn request(&mut self, request: Request) {
        self.send(request.0);
    }

    /// Lets a plugin run again after it failed or the person stopped it.
    pub(crate) fn forgive(&mut self, id: &str) {
        self.failed.remove(id);
        self.stopped.remove(id);
    }

    /// Turns a plugin on. The person allowed the version that is installed now to run.
    pub(crate) fn allow(&mut self, id: &str) {
        self.forgive(id);
        if let Some(entry) = self.installed(id) {
            let sha256 = entry.package.release.sha256.clone();
            self.send(Task::Allow {
                plugin: id.to_owned(),
                sha256,
            });
        }
    }

    /// Turns every VS Code extension off: another one is about to run.
    pub(crate) fn disable_vsix(&mut self) {
        let on: Vec<String> = self
            .snapshot
            .installed
            .iter()
            .filter(|entry| entry.permit() == Permit::On)
            .map(|entry| &entry.package.release)
            .filter(|release| release.format == Format::Vsix)
            .map(|release| release.id.clone())
            .collect();
        for id in on {
            self.send(Task::Disable(id));
        }
    }
}

impl App {
    pub(super) fn poll_marketplace(&mut self, ctx: &Context) {
        if self.marketplace.submit.is_none() {
            return;
        }
        while let Some(event) = self
            .marketplace
            .events
            .as_ref()
            .and_then(|inbox| inbox.try_recv().ok())
        {
            self.marketplace_event(event, ctx);
        }
        if self.marketplace.vsix.is_some() && !self.extensions.active() {
            self.marketplace.vsix = None;
        }
        self.marketplace.sdk.retain(|_, active| !active.stopped());
        self.run_marketplace_plugins();
        self.sync_target_plugins();
    }

    fn marketplace_event(&mut self, event: Event, ctx: &Context) {
        match event {
            Event::Snapshot(state) => {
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
                self.marketplace.ready = true;
                self.marketplace.snapshot = state;
                self.enable_engines();
            }
            Event::Error(error) => {
                if self.run_editor.is_some() {
                    // Plugins are installed from the tab with run targets too.
                    self.status.clone_from(&error);
                }
                self.marketplace.notice = error;
            }
            // The page goes on to the plugin, which waits for the consent.
            Event::Installed(id) => self.plugins_page.show_installed(id),
            Event::Prepared {
                plugin,
                ticket,
                result,
            } => {
                if self.marketplace.pending.get(&plugin) != Some(&ticket) {
                    return;
                }
                self.marketplace.pending.remove(&plugin);
                let started = result.and_then(|package| {
                    let root = self.workspace.as_ref().map(|open| open.root().to_owned());
                    // Without a project this attempt would not be pending any more.
                    root.map_or(Ok(()), |root| {
                        self.activate_marketplace(&root, *package, ctx)
                    })
                });
                if let Err(message) = started {
                    self.status.clone_from(&message);
                    self.marketplace.failed.insert(plugin, message);
                }
            }
        }
    }

    /// The database engines that can be used. One from a catalog that is turned off takes the
    /// bundled one with it.
    pub(super) fn enable_engines(&mut self) {
        for kind in neruvik_database::Kind::ENGINES {
            let id = kind.plugin_id();
            let market = &self.marketplace;
            let off = market
                .installed(id)
                .is_some_and(|entry| entry.permit() == Permit::Off);
            let there = crate::database::plugin::enabled(kind) || market.databases.contains_key(id);
            self.db.enable_engine(kind, there && !off);
        }
    }

    /// Stops what should not run any more and starts what should.
    fn run_marketplace_plugins(&mut self) {
        let market = &self.marketplace;
        let vsix = market.vsix.iter();
        let native = market.native.iter().map(|active| &active.release);
        let databases = market.databases.values().map(|active| &active.release);
        let sdk = market.sdk.values().map(|active| &active.package.release);
        let stale: Vec<String> = vsix
            .chain(native)
            .chain(databases)
            .chain(sdk)
            .filter(|release| {
                !market.installed(&release.id).is_some_and(|entry| {
                    entry.permit() == Permit::On && entry.package.release.sha256 == release.sha256
                })
            })
            .map(|release| release.id.clone())
            .collect();
        if !stale.is_empty() {
            for id in &stale {
                self.stop_marketplace(id);
            }
            // The bundled engine is back in the place of the one from a catalog.
            self.enable_engines();
        }
        if self.workspace.is_none() {
            return;
        }
        let market = &mut self.marketplace;
        let wanted: Vec<Box<Package>> = market
            .snapshot
            .installed
            .iter()
            .filter(|entry| {
                let id = &entry.package.release.id;
                entry.permit() == Permit::On
                    && market.running(id).is_none()
                    && !market.pending.contains_key(id)
                    && !market.failed.contains_key(id)
                    && !market.stopped.contains(id)
            })
            .map(|entry| Box::new(entry.package.clone()))
            .collect();
        for package in wanted {
            market.ticket = market.ticket.wrapping_add(1);
            let (id, ticket) = (package.release.id.clone(), market.ticket);
            // With a full queue the next frame tries again.
            if market.try_send(Task::Prepare(package, ticket)) {
                market.pending.insert(id, ticket);
            }
        }
    }

    fn activate_marketplace(
        &mut self,
        root: &Path,
        package: Prepared,
        ctx: &Context,
    ) -> Result<(), String> {
        match &package.runtime {
            Runtime::Vsix(extension) => {
                self.stop_marketplace_vsix();
                self.extensions
                    .activate(root, extension, Some(package.directory), ctx)?;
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
        }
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

    /// Turns a plugin from a catalog on, with what else that takes.
    pub(super) fn allow_catalog_plugin(&mut self, id: &str) {
        let entry = self.marketplace.installed(id);
        if entry.is_some_and(|entry| entry.package.release.format == Format::Vsix) {
            // One VS Code extension runs at a time.
            self.extension_off();
        }
        if id == neruvik_plugin_api::ELASTIC_ID && !self.preferences.elasticsearch_enabled {
            // The package takes the place of the bundled one, which is off.
            self.enable_elastic(true);
        }
        self.marketplace.allow(id);
    }

    /// Stops a plugin until the person starts it, or opens a project.
    pub(super) fn pause_marketplace(&mut self, id: &str) {
        self.marketplace.stopped.insert(id.to_owned());
        self.stop_marketplace(id);
    }

    /// Starts a plugin that was stopped or failed.
    pub(super) fn restart_marketplace(&mut self, id: &str) {
        self.stop_marketplace(id);
        if let Some(active) = self.marketplace.sdk.remove(id) {
            active.retire();
        }
        self.marketplace.forgive(id);
    }

    fn stop_marketplace(&mut self, plugin: &str) {
        self.marketplace.pending.remove(plugin);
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
            self.stop_marketplace_vsix();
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
        self.marketplace.pending.clear();
        self.marketplace.failed.clear();
        self.marketplace.stopped.clear();
        for (_, active) in std::mem::take(&mut self.marketplace.sdk) {
            active.retire();
        }
        for kind in neruvik_database::Kind::ENGINES {
            self.restore_database(kind);
        }
        self.stop_marketplace_vsix();
        self.restore_bundled_elastic();
    }

    fn stop_marketplace_vsix(&mut self) {
        if self.marketplace.vsix.take().is_some() {
            self.extensions.stop();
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
