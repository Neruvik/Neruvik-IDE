use super::catalog::{Format, Source, SourceKind};
use super::sdk::ActiveSdk;
use super::store::{Installation, Package, Snapshot};
use super::worker::Task;
use egui::Ui;
use std::collections::BTreeMap;
use std::path::Path;

pub(super) enum Action {
    Task(Task),
    Activate(std::path::PathBuf, Box<Package>),
    Stop(String),
    Change(Task, String),
}

pub(super) struct ActivePlugins<'a> {
    pub vsix: Option<&'a str>,
    pub bundled: BTreeMap<&'a str, &'a str>,
    pub sdk: &'a mut BTreeMap<String, ActiveSdk>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Installed,
    Updates,
}

#[derive(Default)]
pub(super) struct View {
    search: String,
    filter: Filter,
    page: usize,
    draft: Source,
    token: String,
    token_for: Option<i64>,
}

const PAGE_SIZE: usize = 24;
const SOURCE_KINDS: [SourceKind; 5] = [
    SourceKind::Registry,
    SourceKind::Local,
    SourceKind::GitHubOrganization,
    SourceKind::GitHubUser,
    SourceKind::GitHubRepository,
];

impl View {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &Snapshot,
        installed: &[Installation],
        project: Option<&Path>,
        active: &mut ActivePlugins<'_>,
    ) -> Option<Action> {
        let action = self.sources(ui, state);
        if project.is_none() {
            ui.label(t!("marketplace.open_project"));
        }
        ui.push_id("marketplace-catalog", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(t!("marketplace.search"))
                        .char_limit(180),
                );
                egui::ComboBox::from_id_salt("filter")
                    .selected_text(self.filter.label())
                    .show_ui(ui, |ui| {
                        for filter in [Filter::All, Filter::Installed, Filter::Updates] {
                            ui.selectable_value(&mut self.filter, filter, filter.label());
                        }
                    });
            });
            let listings = listings(state, installed, &self.search, self.filter);
            let paged = self.pages(ui, &listings);
            let mut chosen = action;
            for (id, listing) in paged {
                let card = ui
                    .push_id(id, |ui| {
                        listing.show(
                            ui,
                            project,
                            active.vsix,
                            active.bundled.get(id.1).copied(),
                            active.sdk.get_mut(id.1),
                        )
                    })
                    .inner;
                chosen = chosen.or(card);
            }
            chosen
        })
        .inner
    }

    fn pages<'a, K, T>(&mut self, ui: &mut Ui, rows: &'a [(K, T)]) -> &'a [(K, T)] {
        let count = rows.len().div_ceil(PAGE_SIZE);
        if count == 0 {
            self.page = 0;
            ui.label(t!("marketplace.no_results"));
            return rows;
        }
        self.page = self.page.min(count - 1);
        if count > 1 {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.page > 0, egui::Button::new("←"))
                    .clicked()
                {
                    self.page -= 1;
                }
                ui.label(format!("{}/{}", self.page + 1, count));
                if ui
                    .add_enabled(self.page + 1 < count, egui::Button::new("→"))
                    .clicked()
                {
                    self.page += 1;
                }
            });
        }
        &rows[self.page * PAGE_SIZE..((self.page + 1) * PAGE_SIZE).min(rows.len())]
    }

    fn sources(&mut self, ui: &mut Ui, state: &Snapshot) -> Option<Action> {
        ui.collapsing(t!("marketplace.sources"), |ui| {
            let mut task = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button(t!("marketplace.refresh")).clicked() {
                    task = Some(Task::Refresh);
                }
                let mut hours = state.hours;
                ui.label(t!("marketplace.hours"));
                let change = ui.add(egui::DragValue::new(&mut hours).range(1..=168));
                if change.changed()
                    && (change.drag_stopped() || change.lost_focus() || !change.dragged())
                {
                    task = Some(Task::Hours(hours));
                }
            });
            for sub in &state.sources {
                ui.push_id(sub.id, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&sub.source.name);
                        if ui.button(t!("marketplace.unsubscribe")).clicked() {
                            task = Some(Task::Unsubscribe(sub.id));
                        }
                        if sub.source.authenticated
                            && ui.button(t!("marketplace.change_token")).clicked()
                        {
                            self.token_for = Some(sub.id);
                            self.token.clear();
                        }
                    });
                    ui.label(source_kind(sub.source.kind));
                    ui.add(egui::Label::new(&sub.source.catalog).selectable(true));
                    if let Some(error) = &sub.error {
                        ui.label(error);
                    }
                    if self.token_for == Some(sub.id) {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.token)
                                .password(true)
                                .hint_text(t!("marketplace.token")),
                        );
                        if ui.button(t!("marketplace.save_token")).clicked()
                            && !self.token.is_empty()
                        {
                            self.token_for = None;
                            task = Some(Task::ChangeToken(
                                sub.id,
                                sub.source.clone(),
                                std::mem::take(&mut self.token),
                            ));
                        }
                    }
                });
            }
            task.or_else(|| self.add_source(ui)).map(Action::Task)
        })
        .body_returned
        .flatten()
    }

    fn add_source(&mut self, ui: &mut Ui) -> Option<Task> {
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.name)
                .hint_text(t!("marketplace.source_name")),
        );
        egui::ComboBox::from_id_salt("source-kind")
            .selected_text(source_kind(self.draft.kind))
            .show_ui(ui, |ui| {
                for kind in SOURCE_KINDS {
                    ui.selectable_value(&mut self.draft.kind, kind, source_kind(kind));
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.catalog)
                .hint_text(t!("marketplace.catalog_location")),
        );
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.public_key)
                .hint_text(t!("marketplace.public_key")),
        );
        if self.draft.kind == SourceKind::Local {
            self.draft.authenticated = false;
        } else {
            ui.checkbox(&mut self.draft.authenticated, t!("marketplace.private"));
            if self.draft.authenticated && self.token_for.is_none() {
                ui.add(
                    egui::TextEdit::singleline(&mut self.token)
                        .password(true)
                        .hint_text(t!("marketplace.token")),
                );
            }
        }
        if !ui.button(t!("marketplace.subscribe")).clicked() {
            return None;
        }
        let token = if self.token_for.is_none() {
            std::mem::take(&mut self.token)
        } else {
            String::new()
        };
        Some(Task::Add(self.draft.clone(), token))
    }
}

impl Filter {
    fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::All => t!("marketplace.all"),
            Self::Installed => t!("marketplace.installed"),
            Self::Updates => t!("marketplace.updates"),
        }
    }
}

fn source_kind(kind: SourceKind) -> std::borrow::Cow<'static, str> {
    match kind {
        SourceKind::Registry => t!("marketplace.registry"),
        SourceKind::Local => t!("marketplace.local"),
        SourceKind::GitHubOrganization => t!("marketplace.github_org"),
        SourceKind::GitHubUser => t!("marketplace.github_user"),
        SourceKind::GitHubRepository => t!("marketplace.github_repo"),
    }
}

#[derive(Default)]
struct Listing<'a> {
    latest: Option<&'a Package>,
    installed: Option<&'a Installation>,
    pin_conflict: bool,
}

impl Listing<'_> {
    fn package(&self) -> Option<&Package> {
        self.latest
            .or_else(|| self.installed.map(|entry| &entry.package))
    }

    fn update(&self) -> Option<&Package> {
        let latest = self.latest?;
        let installed = self.installed?;
        (!self.pin_conflict
            && latest.same_source(&installed.package)
            && latest.newer_than(&installed.package)
            && latest.release.compatibility().is_ok())
        .then_some(latest)
    }

    fn show(
        &self,
        ui: &mut Ui,
        project: Option<&Path>,
        vsix: Option<&str>,
        bundled: Option<&str>,
        sdk: Option<&mut ActiveSdk>,
    ) -> Option<Action> {
        let package = self.package()?;
        let release = &package.release;
        ui.separator();
        ui.strong(&release.name);
        let source = &package.source.name;
        ui.label(t!(
            "marketplace.entry_source",
            id = release.id,
            source = source,
            publisher = release.publisher
        ));
        if !release.summary.is_empty() {
            ui.label(&release.summary);
        }
        let format = match release.format {
            Format::Vsix => "VSIX",
            Format::Native => "Native",
        };
        ui.label(format!("{format} · v{}", release.version));
        let incompatibility = release.compatibility().err();
        if let Some(reason) = &incompatibility {
            ui.label(reason);
        }
        if self.pin_conflict {
            ui.label(t!("marketplace.error.conflict"));
        }
        let root = project?;
        if let Some(installation) = self.installed {
            let installed = &installation.package.release;
            let sdk = sdk.filter(|worker| worker.package.release.sha256 == installed.sha256);
            let hash = match installed.format {
                Format::Vsix => vsix,
                Format::Native => sdk
                    .as_ref()
                    .map(|worker| worker.package.release.sha256.as_str())
                    .or(bundled),
            };
            let action = self.installed_actions(ui, root, installation, hash);
            if let Some(worker) = sdk {
                worker.show(ui);
            }
            return action;
        }
        if incompatibility.is_none()
            && !self.pin_conflict
            && ui.button(t!("marketplace.install")).clicked()
        {
            return Some(Action::Task(Task::Install(
                root.to_owned(),
                Box::new(package.clone()),
            )));
        }
        None
    }

    fn installed_actions(
        &self,
        ui: &mut Ui,
        root: &Path,
        installation: &Installation,
        active: Option<&str>,
    ) -> Option<Action> {
        let installed = &installation.package.release;
        let id = &installed.id;
        ui.label(t!(
            "marketplace.version_installed",
            version = installed.version
        ));
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if active == Some(installed.sha256.as_str()) {
                if ui.button(t!("marketplace.stop")).clicked() {
                    action = Some(Action::Stop(id.clone()));
                }
            } else if ui
                .add_enabled(
                    !installation.disabled,
                    egui::Button::new(t!("marketplace.allow_run")),
                )
                .on_hover_text(t!("marketplace.execution_trust"))
                .clicked()
            {
                action = Some(Action::Activate(
                    root.to_owned(),
                    Box::new(installation.package.clone()),
                ));
            }
            if let Some(update) = self.update()
                && ui
                    .button(t!("marketplace.update", version = update.release.version))
                    .clicked()
            {
                action = Some(Action::Change(
                    Task::Install(root.to_owned(), Box::new(update.clone())),
                    id.clone(),
                ));
            }
            if installation.previous.is_some() && ui.button(t!("marketplace.rollback")).clicked() {
                action = Some(Action::Change(
                    Task::Rollback(root.to_owned(), id.clone()),
                    id.clone(),
                ));
            }
            if ui.button(t!("marketplace.remove")).clicked() {
                action = Some(Action::Change(
                    Task::Remove(root.to_owned(), id.clone()),
                    id.clone(),
                ));
            }
        });
        let mut enabled = !installation.disabled;
        if ui
            .checkbox(&mut enabled, t!("marketplace.allow_project"))
            .changed()
        {
            action = Some(Action::Change(
                Task::SetDisabled(root.to_owned(), id.clone(), !enabled),
                id.clone(),
            ));
        }
        action
    }
}

fn listings<'a>(
    state: &'a Snapshot,
    installed: &'a [Installation],
    search: &str,
    filter: Filter,
) -> Vec<((i64, &'a str), Listing<'a>)> {
    let mut listings = BTreeMap::<_, Listing<'_>>::new();
    for package in &state.releases {
        let id = package.release.id.as_str();
        let entry = listings.entry((package.subscription, id)).or_default();
        let prefer = match entry.latest {
            Some(current) => {
                let (available, current_available) = (
                    package.release.compatibility().is_ok(),
                    current.release.compatibility().is_ok(),
                );
                available && !current_available
                    || (available == current_available
                        && package.release.version > current.release.version)
            }
            None => true,
        };
        if prefer {
            entry.latest = Some(package);
        }
        entry.pin_conflict = installed.iter().any(|entry| {
            entry.package.release.id == id && entry.package.subscription != package.subscription
        });
    }
    for value in installed {
        let package = &value.package;
        listings
            .entry((package.subscription, package.release.id.as_str()))
            .or_default()
            .installed = Some(value);
    }
    let search = search.to_lowercase();
    listings
        .into_iter()
        .filter(|(_, listing)| {
            let allowed = match filter {
                Filter::All => true,
                Filter::Installed => listing.installed.is_some(),
                Filter::Updates => listing.update().is_some(),
            };
            allowed
                && listing.package().is_some_and(|package| {
                    let release = &package.release;
                    search.is_empty()
                        || [
                            &release.id,
                            &release.name,
                            &release.summary,
                            &release.publisher,
                            &package.source.name,
                        ]
                        .iter()
                        .any(|value| value.to_lowercase().contains(&search))
                })
        })
        .collect()
}
