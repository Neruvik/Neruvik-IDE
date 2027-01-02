//! Plugins with run targets from the Marketplace: what the project has installed, and what the
//! subscribed catalogs offer.

use super::store::{Package, Permit};
use super::worker::Task;
use super::{Activity, Marketplace};
use crate::App;
use crate::run_targets::plugins::{Absence, Plugins, SharedHost};
use crate::runs::PluginOffer;
use neruvik_plugin_api::{debuggers, targets};
use std::collections::BTreeMap;

impl Marketplace {
    /// The newest release of each plugin with run targets that can be installed here and is not
    /// among these plugins.
    pub(crate) fn target_offers(&self, known: &Plugins) -> Vec<PluginOffer> {
        self.offered()
            .into_values()
            .filter(|package| known.find(&package.release.id).is_none())
            .map(|package| PluginOffer {
                id: package.release.id.clone(),
                name: package.release.name.clone(),
                summary: package.release.summary.clone(),
            })
            .collect()
    }

    fn offered(&self) -> BTreeMap<&str, &Package> {
        let mut newest: BTreeMap<&str, &Package> = BTreeMap::new();
        for package in &self.snapshot.releases {
            let release = &package.release;
            if !release.has_run_targets() || release.compatibility().is_err() {
                continue;
            }
            let entry = newest.entry(&release.id).or_insert(package);
            if package.newer_than(entry) {
                *entry = package;
            }
        }
        newest
    }
}

impl App {
    /// Tells the registries which Marketplace plugins there are.
    pub(super) fn sync_target_plugins(&mut self) {
        let targets = self.market_plugins(targets::CAPABILITY);
        self.target_plugins.set_third_party(targets.into_iter());
        let debuggers = self.market_plugins(debuggers::CAPABILITY);
        self.debug_plugins.set_third_party(debuggers.into_iter());
    }

    /// The installed plugins with a capability.
    fn market_plugins(
        &self,
        capability: &str,
    ) -> Vec<(String, String, Result<SharedHost, Absence>)> {
        let market = &self.marketplace;
        let root = self.workspace.as_ref().map(crate::Workspace::root);
        let installed = market.snapshot.installed.iter().filter(|entry| {
            let release = &entry.package.release;
            root.is_some() && release.provides(capability)
        });
        let plugins = installed.map(|entry| {
            let release = &entry.package.release;
            let active = market.sdk.get(&release.id);
            let host = match market.activity(entry, root) {
                Activity::Waiting => Err(Absence::Waiting),
                Activity::Off => Err(Absence::Disabled),
                Activity::Stopped | Activity::Failed(_) => Err(Absence::Stopped),
                Activity::Running | Activity::Starting | Activity::NoProject => active
                    .map(super::sdk::ActiveSdk::shared_host)
                    .ok_or(Absence::Starting),
            };
            (release.id.clone(), release.name.clone(), host)
        });
        plugins.collect()
    }

    /// Turns an installed plugin on or starts it again. A version that the person did not allow
    /// to run yet goes on waiting. False when the plugin is not from here.
    pub(crate) fn enable_marketplace_plugin(&mut self, id: &str) -> bool {
        let market = &mut self.marketplace;
        let Some(entry) = market.installed(id) else {
            return false;
        };
        match entry.permit() {
            Permit::On => market.forgive(id),
            Permit::Off => market.allow(id),
            Permit::Waiting => {}
        }
        true
    }

    /// Starts an installed plugin: the person allowed it to run.
    pub(crate) fn allow_target_plugin(&mut self, id: &str) {
        self.marketplace.allow(id);
    }

    pub(crate) fn install_target_plugin(&mut self, id: &str) {
        let market = &mut self.marketplace;
        if let Some(package) = market.offered().remove(id).cloned() {
            market.send(Task::Install(Box::new(package)));
        }
    }
}
