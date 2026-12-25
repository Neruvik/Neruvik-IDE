//! Plugins with run targets from the Marketplace: what the project has installed, and what the
//! subscribed catalogs offer.

use super::Marketplace;
use super::store::Package;
use super::worker::Task;
use crate::App;
use crate::run_targets::plugins::{Absence, Plugins};
use crate::runs::PluginOffer;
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
        if self.project.is_none() || self.displayed_project != self.project {
            return newest;
        }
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
    /// Tells the registry of run targets which Marketplace plugins the project has.
    pub(super) fn sync_target_plugins(&mut self) {
        let market = &self.marketplace;
        let current = market.project.is_some() && market.displayed_project == market.project;
        let installed = market.snapshot.installed.iter().filter(|entry| {
            let release = &entry.package.release;
            current && release.has_run_targets()
        });
        let plugins = installed.map(|entry| {
            let release = &entry.package.release;
            let active = market.sdk.get(&release.id);
            let host = if entry.disabled {
                Err(Absence::Disabled)
            } else {
                active
                    .map(super::sdk::ActiveSdk::shared_host)
                    .ok_or(Absence::Waiting)
            };
            (release.id.clone(), release.name.clone(), host)
        });
        self.target_plugins.set_third_party(plugins);
    }

    /// Lets the project use an installed plugin again. False when it is not from here.
    pub(crate) fn enable_marketplace_plugin(&mut self, id: &str) -> bool {
        let market = &mut self.marketplace;
        let Some(project) = market.project.clone() else {
            return false;
        };
        let installed = &market.snapshot.installed;
        if !installed.iter().any(|entry| entry.package.release.id == id) {
            return false;
        }
        market.send(Task::SetDisabled(project, id.to_owned(), false));
        true
    }

    /// Starts an installed plugin: the person allowed it to run.
    pub(crate) fn allow_target_plugin(&mut self, id: &str) {
        let market = &mut self.marketplace;
        let installed = &market.snapshot.installed;
        let entry = installed
            .iter()
            .find(|entry| entry.package.release.id == id);
        let package = entry.map(|entry| Box::new(entry.package.clone()));
        if let (Some(project), Some(package)) = (market.project.clone(), package) {
            market.activate(project, package);
        }
    }

    pub(crate) fn install_target_plugin(&mut self, id: &str) {
        let market = &mut self.marketplace;
        let package = market.offered().remove(id).cloned().map(Box::new);
        if let (Some(project), Some(package)) = (market.project.clone(), package) {
            market.send(Task::Install(project, package));
        }
    }
}
