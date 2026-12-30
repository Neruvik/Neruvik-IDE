//! What the page with plugins shows of the Marketplace: the plugins installed from catalogs, the
//! catalogs, and their sources.

use super::catalog::{Field, Format, Release, Source, SourceKind};
use super::store::{Installation, Package, Permit, Snapshot, Subscription};
use super::worker::Task;
use super::{Activity, Marketplace, Request};
use crate::button::ActionButton;
use crate::drop_down::DropDown;
use crate::message::Message;
use crate::plugins::parts::{self, Head, Picked, Row, Switch, Tone};
use crate::plugins::{Action, Chosen, State, consent, failed, search, title};
use crate::preferences::widgets::{Hint, Number, hint_row, number_field};
use crate::text_field::TextField;
use egui::Ui;
use neruvik_plugin_api::{targets, ui as plugin_ui};
use neruvik_plugin_host::Status;
use std::collections::BTreeMap;
use std::path::Path;

/// The width of the fields of a source.
const FIELD: f32 = 240.0;

/// A plugin of one of the sources.
type Key = (i64, String);

#[derive(Default)]
pub(super) struct View {
    search: String,
    chosen: Option<Key>,
    /// The name of the source with the details. Names are unique.
    source: Option<String>,
    /// The new source, while the person describes it.
    draft: Option<Draft>,
    /// The new token of a source.
    token: Option<String>,
}

#[derive(Default)]
struct Draft {
    source: Source,
    token: String,
    /// The person tried to add it, so what is wrong shows beside the fields.
    checked: bool,
}

const SOURCE_KINDS: [SourceKind; 5] = [
    SourceKind::Registry,
    SourceKind::Local,
    SourceKind::GitHubOrganization,
    SourceKind::GitHubUser,
    SourceKind::GitHubRepository,
];

fn market(task: Task) -> Action {
    Action::Market(Request(task))
}

impl Marketplace {
    /// The rows of the installed plugins.
    pub(crate) fn installed_rows(&self, project: Option<&Path>) -> Vec<Row<Chosen>> {
        let rows = self.snapshot.installed.iter().map(|entry| {
            let release = &entry.package.release;
            let version = &release.version;
            let activity = self.activity(entry, project);
            let (detail, tone) = match activity {
                Activity::Waiting => (t!("plugins.state.waiting").into_owned(), Tone::Asks),
                _ if self.trouble(entry, project).is_some() => {
                    (t!("plugins.state.failed").into_owned(), Tone::Wrong)
                }
                _ => match (self.updates.get(&release.id), activity) {
                    (Some(update), _) => (format!("{version} → {update}"), Tone::News),
                    (None, Activity::Running) => {
                        let state = t!("plugins.state.running");
                        (format!("{version} · {state}"), Tone::Quiet)
                    }
                    (None, _) => (version.to_string(), Tone::Quiet),
                },
            };
            Row {
                key: Chosen::Catalog(release.id.clone()),
                name: release.name.clone(),
                detail,
                tone,
                switch: Some(Switch::of(entry.permit() == Permit::On)),
                note: String::new(),
                dim: false,
            }
        });
        rows.collect()
    }

    /// Why an installed plugin that should run does not.
    fn trouble(&self, entry: &Installation, project: Option<&Path>) -> Option<String> {
        match self.activity(entry, project) {
            Activity::Failed(message) => Some(message.to_owned()),
            Activity::Running => match self.sdk.get(&entry.package.release.id)?.status() {
                Status::Failed(error) => Some(super::transfer::native_error(&error)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The details of an installed plugin.
    pub(crate) fn installed_details(
        &mut self,
        ui: &mut Ui,
        id: &str,
        project: Option<&Path>,
    ) -> Option<Action> {
        let entry = self.installed(id)?.clone();
        let release = &entry.package.release;
        let key = || Chosen::Catalog(id.to_owned());
        let update = self.newer_release(&entry).cloned();
        let label = update
            .as_ref()
            .map(|update| t!("marketplace.update", version = update.release.version));
        let mut action = None;
        let head = Head {
            name: &release.name,
            meta: &meta(release),
            about: &release.summary,
            button: label.as_deref(),
        };
        if head.show(ui)
            && let Some(update) = update
        {
            action = Some(market(Task::Install(Box::new(update))));
        }
        if entry.permit() == Permit::Waiting && consent(ui) {
            action = Some(Action::Allow(key()));
        }
        let trouble = self.trouble(&entry, project);
        if let Some(trouble) = &trouble
            && failed(ui, trouble)
        {
            action = Some(Action::Start(key()));
        }
        let hint = match (entry.permit(), release.format) {
            (Permit::Waiting, _) => t!("plugins.enabled.consent"),
            (_, Format::Vsix) => t!("plugins.enabled.vsix"),
            (_, Format::Native) => t!("plugins.enabled.hint"),
        };
        let switch = Switch::of(entry.permit() == Permit::On);
        if let Some(on) = parts::switch_row(ui, switch, &hint) {
            action = Some(if on {
                Action::Allow(key())
            } else {
                Action::Disable(key())
            });
        }
        if trouble.is_none()
            && let Some(state) = self.state(&entry, project)
        {
            action = state.row(ui, key()).or(action);
        }
        if let Some(active) = self.sdk.get_mut(id) {
            active.show(ui);
        }
        self.package_rows(ui, &entry.package);
        if let Some(previous) = &entry.previous {
            let version = previous.release.version.to_string();
            let label = t!("plugins.previous");
            let hint = Hint::quiet(&version);
            if parts::action(ui, &label, hint, &t!("marketplace.rollback")) {
                action = Some(market(Task::Rollback(id.to_owned())));
            }
        }
        let name = t!("plugins.remove.named", name = release.name);
        if parts::removal(
            ui,
            &t!("plugins.remove.label"),
            &t!("plugins.remove.hint"),
            &name,
        ) {
            action = Some(Action::Remove(key()));
        }
        action
    }

    fn state(&self, entry: &Installation, project: Option<&Path>) -> Option<State> {
        Some(match self.activity(entry, project) {
            Activity::NoProject => State::NoProject,
            Activity::Starting => State::Starting,
            Activity::Stopped => State::Stopped,
            Activity::Running => match self.sdk.get(&entry.package.release.id) {
                None => State::Running(None),
                Some(active) => match active.status() {
                    Status::Running { pid, .. } => State::Running(Some(pid)),
                    _ => State::Starting,
                },
            },
            Activity::Off | Activity::Waiting | Activity::Failed(_) => return None,
        })
    }

    /// What is known about a package before it runs.
    fn package_rows(&self, ui: &mut Ui, package: &Package) {
        let release = &package.release;
        parts::value(ui, &t!("plugins.adds"), None, &adds(release), false);
        let mut sources = self.snapshot.sources.iter();
        let hint = if sources.any(|source| source.id == package.subscription) {
            t!("plugins.source.verified")
        } else {
            t!("plugins.source.gone")
        };
        let source = &package.source.name;
        parts::value(ui, &t!("plugins.source"), Some(&hint), source, false);
        parts::value(ui, &t!("plugins.id"), None, &release.id, true);
    }

    /// The newest release that an installed plugin can be updated to.
    fn newer_release(&self, entry: &Installation) -> Option<&Package> {
        let id = &entry.package.release.id;
        let version = self.updates.get(id)?;
        self.snapshot.releases.iter().find(|package| {
            package.same_source(&entry.package)
                && package.release.version == *version
                && package.release.compatibility().is_ok()
        })
    }

    /// Whether the catalogs can be shown. Says why not.
    fn catalogs_ready(&self, ui: &mut Ui) -> bool {
        if self.submit.is_none() {
            ui.label(t!("marketplace.unavailable"));
            return false;
        }
        if !self.ready {
            ui.spinner();
        }
        self.ready
    }

    pub(crate) fn catalog_view(&mut self, ui: &mut Ui, height: f32) -> Option<Action> {
        if !self.catalogs_ready(ui) {
            return None;
        }
        if self.snapshot.sources.is_empty() {
            return self.without_sources(ui, height);
        }
        let listings = listings(&self.snapshot, &self.view.search);
        let groups = catalog_groups(&listings);
        let mut rows = groups.iter().flat_map(|(_, rows)| rows);
        let chosen = rows
            .clone()
            .find(|row| Some(&row.key) == self.view.chosen.as_ref())
            .or_else(|| rows.next())
            .map(|row| row.key.clone());
        let checked = self.snapshot.sources.iter().map(|source| source.checked);
        let checked = checked.max().filter(|time| *time > 0);
        let (left, right) = parts::panes(ui, height);
        let mut action = None;
        let search_text = &mut self.view.search;
        let empty = t!("marketplace.no_results");
        let picked = parts::pane(ui, left, "catalog", |ui| {
            search(ui, search_text, &t!("marketplace.search"));
            parts::list(ui, &groups, chosen.as_ref(), &empty, 1, |ui| {
                parts::footer(ui, |ui| {
                    if let Some(time) = checked {
                        let ago = crate::git::ago(time);
                        parts::quiet(ui, &t!("plugins.refreshed", ago = ago));
                    }
                    if parts::footer_action(ui, &t!("marketplace.refresh"), true) {
                        action = Some(market(Task::Refresh));
                    }
                });
            })
        });
        let listing = chosen
            .as_ref()
            .and_then(|key| listings.iter().find(|(id, _)| id == key));
        if let Some((_, listing)) = listing {
            let details = parts::details(ui, right, |ui| self.catalog_details(ui, listing));
            action = action.or(details);
        }
        if let Some(Picked::Row(key)) = picked {
            self.view.chosen = Some(key);
        } else if chosen.is_some() {
            self.view.chosen = chosen;
        }
        action
    }

    /// What a new user sees in place of the catalog.
    fn without_sources(&mut self, ui: &mut Ui, height: f32) -> Option<Action> {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::hover(),
        );
        parts::pane(ui, rect, "no-sources", |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(height * 0.3);
                title(ui, &t!("plugins.no_sources"));
                ui.add_space(10.0);
                ui.scope(|ui| {
                    ui.set_max_width(460.0);
                    parts::quiet(ui, &t!("plugins.no_sources.text"));
                });
                ui.add_space(16.0);
                if ui
                    .add(ActionButton::primary(t!("marketplace.subscribe")))
                    .clicked()
                {
                    self.view.draft = Some(Draft::default());
                    return Some(Action::Open(crate::plugins::Tab::Sources));
                }
                ui.add_space(8.0);
                ui.add(ActionButton::secondary(t!("extension.install")))
                    .clicked()
                    .then_some(Action::InstallFile)
            })
            .inner
        })
    }

    fn catalog_details(&self, ui: &mut Ui, listing: &Listing<'_>) -> Option<Action> {
        let package = listing.package;
        let release = &package.release;
        let conflict = listing.installed.is_none() && self.has_installed(&release.id);
        let wrong = release.compatibility().err();
        let wrong =
            wrong.or_else(|| conflict.then(|| t!("marketplace.error.conflict").into_owned()));
        let update = listing
            .installed
            .and_then(|entry| self.newer_release(entry))
            .map(|update| t!("marketplace.update", version = update.release.version));
        let label = match listing.installed {
            _ if wrong.is_some() => None,
            None => Some(t!("marketplace.install")),
            Some(_) => update,
        };
        let head = Head {
            name: &release.name,
            meta: &meta(release),
            about: &release.summary,
            button: label.as_deref(),
        };
        let install = head.show(ui);
        if let Some(wrong) = wrong {
            let message = Message::warning(wrong).title(t!("plugins.unsupported"));
            parts::message(ui, message);
        }
        let mut action = install.then(|| market(Task::Install(Box::new(package.clone()))));
        if let Some(entry) = listing.installed {
            let version = &entry.package.release.version;
            let hint = t!("marketplace.version_installed", version = version);
            let label = t!("plugins.installation");
            if parts::action(ui, &label, Hint::quiet(&hint), &t!("plugins.show")) {
                let chosen = Chosen::Catalog(release.id.clone());
                action = Some(Action::Choose(chosen));
            }
        }
        let kind = match release.format {
            Format::Vsix => t!("plugins.kind.vsix"),
            Format::Native => t!("plugins.kind.native"),
        };
        parts::value(ui, &t!("plugins.kind"), None, &kind, false);
        parts::value(ui, &t!("plugins.works_on"), None, &works_on(release), false);
        self.package_rows(ui, package);
        parts::value(ui, "SHA-256", None, &release.sha256, true);
        ui.add_space(16.0);
        parts::quiet(ui, &t!("plugins.install.hint"));
        action
    }

    pub(crate) fn sources_view(&mut self, ui: &mut Ui, height: f32) -> Option<Action> {
        if !self.catalogs_ready(ui) {
            return None;
        }
        let rows = self.snapshot.sources.iter().map(|sub| self.source_row(sub));
        let groups = [(t!("marketplace.sources").into_owned(), rows.collect())];
        let chosen = if self.view.draft.is_some() || self.snapshot.sources.is_empty() {
            None
        } else {
            let mut sources = self.snapshot.sources.iter();
            sources
                .clone()
                .find(|sub| Some(&sub.source.name) == self.view.source.as_ref())
                .or_else(|| sources.next())
                .cloned()
        };
        let name = chosen.as_ref().map(|sub| sub.source.name.clone());
        let (left, right) = parts::panes(ui, height);
        let mut hours = self.snapshot.hours;
        let mut action = None;
        let empty = t!("plugins.no_sources");
        let picked = parts::pane(ui, left, "sources", |ui| {
            parts::list(ui, &groups, name.as_ref(), &empty, 2, |ui| {
                parts::footer(ui, |ui| {
                    ui.label(egui::RichText::new(t!("marketplace.hours")).size(13.0));
                    let field = Number {
                        id: "refresh-hours",
                        min: 1,
                        max: 168,
                        decimals: 0,
                        suffix: " h",
                        width: 40.0,
                    };
                    if number_field(ui, &field, &mut hours).1 {
                        action = Some(market(Task::Hours(hours)));
                    }
                });
                parts::footer(ui, |ui| {
                    if parts::footer_action(
                        ui,
                        &t!("plugins.new_source"),
                        self.view.draft.is_none(),
                    ) {
                        self.view.draft = Some(Draft::default());
                    }
                });
            })
        });
        if let Some(Picked::Row(name)) = picked {
            self.view.source = Some(name);
            self.view.draft = None;
            self.view.token = None;
        }
        let details = match chosen {
            Some(sub) => parts::details(ui, right, |ui| self.source_details(ui, &sub)),
            None => parts::details(ui, right, |ui| self.new_source(ui)),
        };
        action.or(details)
    }

    fn source_row(&self, sub: &Subscription) -> Row<String> {
        let releases = self.snapshot.releases.iter();
        let ids: std::collections::BTreeSet<_> = releases
            .filter(|package| package.subscription == sub.id)
            .map(|package| &package.release.id)
            .collect();
        let count = crate::i18n::plural("plugins.count", ids.len());
        let (detail, tone) = if sub.error.is_some() {
            (t!("plugins.source.failed").into_owned(), Tone::Wrong)
        } else {
            (
                format!("{} · {count}", source_kind(sub.source.kind)),
                Tone::Quiet,
            )
        };
        Row {
            key: sub.source.name.clone(),
            name: sub.source.name.clone(),
            detail,
            tone,
            switch: None,
            note: String::new(),
            dim: false,
        }
    }

    fn source_details(&mut self, ui: &mut Ui, sub: &Subscription) -> Option<Action> {
        let source = &sub.source;
        let mut meta = source_kind(source.kind).into_owned();
        if sub.checked > 0 {
            let ago = crate::git::ago(sub.checked);
            meta = format!("{meta} · {}", t!("plugins.refreshed", ago = ago));
        }
        Head {
            name: &source.name,
            meta: &meta,
            about: "",
            button: None,
        }
        .show(ui);
        let mut action = None;
        if let Some(error) = &sub.error {
            let text = if sub.has_catalog {
                format!("{error} {}", t!("plugins.source.old"))
            } else {
                error.clone()
            };
            let message = Message::error(text)
                .title(t!("plugins.source.failed"))
                .action(ActionButton::secondary(t!("plugins.check_again")));
            if parts::message(ui, message) {
                action = Some(market(Task::Refresh));
            }
        }
        parts::value(ui, &t!("plugins.address"), None, &source.catalog, true);
        parts::value(ui, &t!("plugins.key"), None, &source.public_key, true);
        if source.authenticated {
            action = self.token_row(ui, sub).or(action);
        }
        let name = t!("plugins.remove.named", name = source.name);
        let label = t!("plugins.remove_source");
        if parts::removal(ui, &label, &t!("plugins.remove_source.hint"), &name) {
            action = Some(market(Task::Unsubscribe(sub.id)));
        }
        action
    }

    /// The token of a private source: only a new one can be entered, the old one never shows.
    fn token_row(&mut self, ui: &mut Ui, sub: &Subscription) -> Option<Action> {
        let label = t!("marketplace.token");
        let hint = t!("plugins.token.hint");
        let Some(token) = &mut self.view.token else {
            let change = t!("marketplace.change_token");
            if parts::action(ui, &label, Hint::quiet(&hint), &change) {
                self.view.token = Some(String::new());
            }
            return None;
        };
        let mut save = false;
        hint_row(ui, &label, None, 32.0, |ui| {
            save = ui
                .add(ActionButton::secondary(t!("marketplace.save_token")))
                .clicked();
            ui.add(TextField::new(token).width(160.0).secret(true).hint(&label));
        });
        if !save || token.is_empty() {
            return None;
        }
        let token = self.view.token.take()?;
        Some(market(Task::ChangeToken(sub.id, sub.source.clone(), token)))
    }

    /// The form of a new source.
    fn new_source(&mut self, ui: &mut Ui) -> Option<Action> {
        title(ui, &t!("plugins.new_source"));
        ui.add_space(6.0);
        parts::quiet(ui, &t!("plugins.new_source.hint"));
        ui.add_space(12.0);
        let draft = self.view.draft.get_or_insert_with(Draft::default);
        let taken = |name: &str| {
            let mut sources = self.snapshot.sources.iter();
            sources.any(|sub| sub.source.name == name)
        };
        let mut problem = draft.source.problem();
        if problem.is_none() && taken(&draft.source.name) {
            let message = t!("marketplace.error.source_name").into_owned();
            problem = Some((Field::Name, message));
        }
        let shown = problem.clone().filter(|_| draft.checked);
        draft.fields(ui, shown.as_ref());
        ui.add_space(16.0);
        let (mut add, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            add = ui
                .add(ActionButton::primary(t!("marketplace.subscribe")))
                .clicked();
            // Without another source there is nothing to go back to.
            if !self.snapshot.sources.is_empty() {
                cancel = ui
                    .add(ActionButton::secondary(t!("plugins.cancel")))
                    .clicked();
            }
        });
        if cancel {
            self.view.draft = None;
            return None;
        }
        if !add {
            return None;
        }
        if problem.is_some() {
            draft.checked = true;
            return None;
        }
        let draft = self.view.draft.take()?;
        self.view.source = Some(draft.source.name.clone());
        Some(market(Task::Add(draft.source, draft.token)))
    }
}

impl Draft {
    fn fields(&mut self, ui: &mut Ui, problem: Option<&(Field, String)>) {
        let source = &mut self.source;
        // The messages are longer than the room beside a field.
        let explain = |ui: &mut Ui, field: Field| {
            if let Some((_, message)) = problem.filter(|(place, _)| *place == field) {
                ui.add_space(8.0);
                let text = egui::RichText::new(message).size(12.0);
                ui.add(egui::Label::new(text.color(crate::pal().error)).wrap());
                ui.add_space(4.0);
            }
        };
        let label = t!("marketplace.source_name");
        hint_row(ui, &label, None, 32.0, |ui| {
            ui.add(TextField::new(&mut source.name).width(FIELD).hint(&label));
        });
        explain(ui, Field::Name);
        hint_row(ui, &t!("plugins.source.kind"), None, 32.0, |ui| {
            DropDown::new(
                t!("plugins.source.kind"),
                SOURCE_KINDS.map(|kind| (kind, source_kind(kind))),
            )
            .width(FIELD)
            .show(ui, &mut source.kind);
        });
        let local = source.kind == SourceKind::Local;
        let hint = if local {
            t!("plugins.address.local")
        } else {
            t!("plugins.address.https")
        };
        hint_row(ui, &t!("plugins.address"), None, 32.0, |ui| {
            ui.add(TextField::new(&mut source.catalog).width(FIELD).hint(&hint));
        });
        let label = t!("plugins.key");
        hint_row(ui, &label, None, 32.0, |ui| {
            ui.add(
                TextField::new(&mut source.public_key)
                    .width(FIELD)
                    .hint(&t!("plugins.key.hint")),
            );
        });
        explain(ui, Field::Key);
        explain(ui, Field::Location);
        if local {
            source.authenticated = false;
            return;
        }
        let label = t!("marketplace.private");
        hint_row(ui, &label, None, 22.0, |ui| {
            crate::checkbox::switch(ui, &mut source.authenticated, &label);
        });
        if source.authenticated {
            let label = t!("marketplace.token");
            let hint = t!("plugins.token.hint");
            hint_row(ui, &label, Some(Hint::quiet(&hint)), 32.0, |ui| {
                ui.add(
                    TextField::new(&mut self.token)
                        .width(FIELD)
                        .secret(true)
                        .hint(&label),
                );
            });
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

/// The publisher and the version, under the name.
fn meta(release: &Release) -> String {
    let version = t!("plugins.version", version = release.version);
    format!("{} · {version}", release.publisher)
}

/// What a plugin adds to Neruvik, by what its signed release declares.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Adds {
    Targets,
    Diagnostics,
    Panel,
    Engine,
    Other,
}

impl Adds {
    const ALL: [Self; 5] = [
        Self::Targets,
        Self::Diagnostics,
        Self::Panel,
        Self::Engine,
        Self::Other,
    ];

    /// The one that decides where the plugin is in the catalog.
    fn first(release: &Release) -> Self {
        let declares = |capability: &str| {
            let mut capabilities = release.capabilities.iter();
            capabilities.any(|name| name == capability)
        };
        if release.format == Format::Vsix {
            Self::Diagnostics
        } else if neruvik_database::Kind::from_plugin(&release.id).is_some() {
            Self::Engine
        } else if declares(targets::CAPABILITY) {
            Self::Targets
        } else if declares(plugin_ui::CAPABILITY) {
            Self::Panel
        } else {
            Self::Other
        }
    }

    fn text(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Targets => t!("plugins.adds.targets"),
            Self::Diagnostics => t!("plugins.adds.diagnostics"),
            Self::Panel => t!("plugins.adds.panel"),
            Self::Engine => t!("plugins.adds.engine"),
            Self::Other => t!("plugins.adds.other"),
        }
    }
}

fn adds(release: &Release) -> std::borrow::Cow<'static, str> {
    let first = Adds::first(release);
    let mut capabilities = release.capabilities.iter();
    if first == Adds::Targets && capabilities.any(|name| name == plugin_ui::CAPABILITY) {
        format!("{}, {}", first.text(), Adds::Panel.text().to_lowercase()).into()
    } else {
        first.text()
    }
}

fn system(platform: &str) -> &str {
    match platform {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

fn works_on(release: &Release) -> String {
    let Some(platform) = &release.platform else {
        return t!("plugins.works_on.all").into_owned();
    };
    let arch = match release.arch.as_deref() {
        Some("aarch64") if platform == "macos" => "Apple Silicon",
        Some("aarch64") => "ARM64",
        Some("x86_64") => "x86-64",
        Some(other) => other,
        None => return system(platform).to_owned(),
    };
    format!("{}, {arch}", system(platform))
}

/// A plugin of one source.
struct Listing<'a> {
    /// The newest release for this computer, or the newest one when there is none.
    package: &'a Package,
    /// The same plugin, when it is installed from this source.
    installed: Option<&'a Installation>,
}

/// The plugins of the sources that match the search.
fn listings<'a>(state: &'a Snapshot, search: &str) -> Vec<(Key, Listing<'a>)> {
    let mut newest = BTreeMap::<(i64, &str), &Package>::new();
    for package in &state.releases {
        let key = (package.subscription, package.release.id.as_str());
        let current = newest.entry(key).or_insert(package);
        let rank = |package: &Package| package.release.compatibility().is_ok();
        let (new, old) = (rank(package), rank(current));
        if new && !old || new == old && package.newer_than(current) {
            *current = package;
        }
    }
    let search = search.trim().to_lowercase();
    newest
        .into_iter()
        .filter(|(_, package)| {
            let release = &package.release;
            [
                &release.id,
                &release.name,
                &release.summary,
                &release.publisher,
                &package.source.name,
            ]
            .iter()
            .any(|text| text.to_lowercase().contains(&search))
        })
        .map(|((source, id), package)| {
            let installed = state.installed.iter().find(|entry| {
                let owner = &entry.package;
                owner.release.id == id && owner.subscription == source
            });
            ((source, id.to_owned()), Listing { package, installed })
        })
        .collect()
}

fn catalog_groups(listings: &[(Key, Listing<'_>)]) -> Vec<(String, Vec<Row<Key>>)> {
    let row = |key: &Key, listing: &Listing<'_>| {
        let release = &listing.package.release;
        let unsupported = release.compatibility().is_err();
        let foreign = release
            .platform
            .as_deref()
            .filter(|platform| *platform != std::env::consts::OS);
        let note = if listing.installed.is_some() {
            t!("plugins.tab.installed").into_owned()
        } else if let Some(platform) = foreign {
            t!("plugins.only_on", system = system(platform)).into_owned()
        } else if unsupported {
            t!("plugins.unsupported.short").into_owned()
        } else {
            String::new()
        };
        Row {
            key: key.clone(),
            name: release.name.clone(),
            detail: format!("{} · {}", release.publisher, release.version),
            tone: Tone::Quiet,
            switch: None,
            note,
            dim: unsupported,
        }
    };
    Adds::ALL
        .into_iter()
        .map(|adds| {
            let rows = listings
                .iter()
                .filter(|(_, listing)| Adds::first(&listing.package.release) == adds)
                .map(|(key, listing)| row(key, listing));
            (adds.text().into_owned(), rows.collect())
        })
        .collect()
}
