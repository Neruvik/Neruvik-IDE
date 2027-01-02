//! The page of the settings with every plugin: those of this distribution, VS Code extensions
//! from files and, with the Marketplace, plugins from catalogs. What the person sets here holds
//! for all projects.

mod bundled;
pub(crate) mod parts;

use crate::button::ActionButton;
use crate::message::Message;
use crate::preferences::widgets::Hint;
#[cfg(feature = "marketplace")]
use crate::segmented::Segmented;
use crate::text_field::TextField;
use crate::{App, Context, Ui, pal};
use parts::{Head, Picked, Row, Switch, Tone};

/// From this width on the choice of the view is on the right of the title.
#[cfg(feature = "marketplace")]
const TABS_BESIDE_TITLE: f32 = 640.0;

/// A view of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Installed,
    #[cfg(feature = "marketplace")]
    Catalog,
    #[cfg(feature = "marketplace")]
    Sources,
}

/// One of the installed plugins. The same ID can come from two places.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Chosen {
    Bundled(String),
    /// A VS Code extension from a file.
    Extension(String),
    #[cfg(feature = "marketplace")]
    Catalog(String),
}

#[derive(Default)]
pub(crate) struct Page {
    pub tab: Tab,
    search: String,
    chosen: Option<Chosen>,
}

impl Page {
    /// Goes to a plugin from a catalog that was just installed or updated.
    #[cfg(feature = "marketplace")]
    pub(crate) fn show_installed(&mut self, id: String) {
        self.show(Chosen::Catalog(id));
    }

    pub(crate) fn show_extension(&mut self, id: String) {
        self.show(Chosen::Extension(id));
    }

    fn show(&mut self, chosen: Chosen) {
        self.tab = Tab::Installed;
        self.search.clear();
        self.chosen = Some(chosen);
    }
}

/// What the person asked for on the page.
pub(crate) enum Action {
    /// Shows the details of an installed plugin.
    Choose(Chosen),
    #[cfg(feature = "marketplace")]
    Open(Tab),
    /// Turns a plugin on. For one that is not bundled this is the consent to run it.
    Allow(Chosen),
    Disable(Chosen),
    Stop(Chosen),
    /// Starts it again after it failed or was stopped.
    Start(Chosen),
    Remove(Chosen),
    InstallFile,
    #[cfg(feature = "marketplace")]
    Market(crate::marketplace::Request),
}

impl App {
    /// The page, `height` tall under its header.
    pub(crate) fn plugins_view(&mut self, ui: &mut Ui, ctx: &Context, height: f32) {
        #[cfg(feature = "marketplace")]
        {
            let tabs = [
                (Tab::Installed, t!("plugins.tab.installed")),
                (Tab::Catalog, t!("plugins.tab.catalog")),
                (Tab::Sources, t!("plugins.tab.sources")),
            ];
            let tabs = Segmented::new(t!("sidebar.plugins.title"), tabs);
            let tab = &mut self.plugins_page.tab;
            let wide = ui.available_width() >= TABS_BESIDE_TITLE;
            // A search in the settings draws the page without its header.
            if wide && self.preferences_search.trim().is_empty() {
                let bottom = ui.cursor().top() - 24.0;
                let place = egui::Rect::from_min_max(
                    egui::pos2(ui.max_rect().left(), bottom - 32.0),
                    egui::pos2(ui.max_rect().right(), bottom),
                );
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                let builder = egui::UiBuilder::new().max_rect(place).layout(layout);
                tabs.show(&mut ui.new_child(builder), tab);
            } else {
                tabs.show(ui, tab);
                ui.add_space(16.0);
            }
        }
        #[cfg(feature = "marketplace")]
        if let Some(problem) = self.marketplace.notice() {
            parts::message(ui, Message::error(problem));
        }
        let action = match self.plugins_page.tab {
            Tab::Installed => self.installed_view(ui, height),
            #[cfg(feature = "marketplace")]
            Tab::Catalog => self.marketplace.catalog_view(ui, height),
            #[cfg(feature = "marketplace")]
            Tab::Sources => self.marketplace.sources_view(ui, height),
        };
        if let Some(action) = action {
            self.plugin_action(action, ctx);
        }
    }

    fn installed_view(&mut self, ui: &mut Ui, height: f32) -> Option<Action> {
        let query = self.plugins_page.search.trim().to_lowercase();
        let mut groups = self.installed_plugins();
        for (_, rows) in &mut groups {
            rows.retain(|row| {
                let texts = [&row.name, &row.detail];
                texts
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query))
            });
        }
        let mut rows = groups.iter().flat_map(|(_, rows)| rows);
        let chosen = self.plugins_page.chosen.take();
        // One that is not there any more gives way to the first one.
        let chosen = rows
            .clone()
            .find(|row| Some(&row.key) == chosen.as_ref())
            .or_else(|| rows.next())
            .map(|row| row.key.clone());
        self.plugins_page.chosen.clone_from(&chosen);
        let (left, right) = parts::panes(ui, height);
        let mut action = None;
        let empty = t!("marketplace.no_results");
        let picked = parts::pane(ui, left, "plugins", |ui| {
            search(ui, &mut self.plugins_page.search, &t!("plugins.search"));
            parts::list(ui, &groups, chosen.as_ref(), &empty, 1, |ui| {
                parts::footer(ui, |ui| {
                    if parts::footer_action(
                        ui,
                        &t!("extension.install"),
                        self.extensions.can_install(),
                    ) {
                        action = Some(Action::InstallFile);
                    }
                    if self.extensions.installing() {
                        ui.spinner();
                    }
                });
            })
        });
        action = match picked {
            Some(Picked::Row(key)) => Some(Action::Choose(key)),
            Some(Picked::Switch(key, false)) => Some(Action::Disable(key)),
            // The consent belongs beside what the plugin can do, which the details say.
            Some(Picked::Switch(key, true)) if self.needs_consent(&key) => {
                Some(Action::Choose(key))
            }
            Some(Picked::Switch(key, true)) => Some(Action::Allow(key)),
            None => action,
        };
        let Some(chosen) = chosen else {
            return action;
        };
        let asked = parts::details(ui, right, |ui| match &chosen {
            Chosen::Bundled(id) => self.bundled_details(ui, id),
            Chosen::Extension(id) => self.extension_details(ui, id),
            #[cfg(feature = "marketplace")]
            Chosen::Catalog(id) => {
                let project = self.workspace.as_ref().map(crate::Workspace::root);
                self.marketplace.installed_details(ui, id, project)
            }
        });
        action.or(asked)
    }

    /// The installed plugins by where they come from.
    fn installed_plugins(&self) -> Vec<(String, Vec<Row<Chosen>>)> {
        let mut groups = Vec::new();
        #[cfg(feature = "marketplace")]
        {
            let project = self.workspace.as_ref().map(crate::Workspace::root);
            let rows = self.marketplace.installed_rows(project);
            groups.push((t!("plugins.group.catalog").into_owned(), rows));
        }
        let extensions = self.extensions.installed().iter().map(|extension| {
            let on = self.preferences.extension.as_ref() == Some(&extension.id);
            let failed = on && self.extensions.failure().is_some();
            Row {
                key: Chosen::Extension(extension.id.clone()),
                name: extension.name.clone(),
                detail: if failed {
                    t!("plugins.state.failed").into_owned()
                } else {
                    extension.version.clone().unwrap_or_default()
                },
                tone: if failed { Tone::Wrong } else { Tone::Quiet },
                switch: Some(Switch::of(on)),
                note: String::new(),
                dim: false,
            }
        });
        groups.push((t!("extension.heading").into_owned(), extensions.collect()));
        groups.push((
            t!("plugins.group.bundled").into_owned(),
            self.bundled_rows(),
        ));
        groups
    }

    /// Whether turning the plugin on lets a program run that the person was not asked about.
    #[cfg_attr(
        not(feature = "marketplace"),
        expect(
            clippy::unused_self,
            reason = "only the Marketplace remembers a consent"
        )
    )]
    fn needs_consent(&self, plugin: &Chosen) -> bool {
        match plugin {
            Chosen::Bundled(_) => false,
            Chosen::Extension(_) => true,
            #[cfg(feature = "marketplace")]
            Chosen::Catalog(id) => self.marketplace.waits(id),
        }
    }

    /// The details of a VS Code extension from a file.
    fn extension_details(&self, ui: &mut Ui, id: &str) -> Option<Action> {
        let mut installed = self.extensions.installed().iter();
        let extension = installed.find(|extension| extension.id == id)?;
        let key = Chosen::Extension(id.to_owned());
        let on = self.preferences.extension.as_deref() == Some(id);
        let mut meta = t!("plugins.kind.vsix").into_owned();
        if let Some(version) = &extension.version {
            meta = format!("{meta} · {}", t!("plugins.version", version = version));
        }
        Head {
            name: &extension.name,
            meta: &meta,
            about: "",
            button: None,
        }
        .show(ui);
        let mut action = None;
        let failure = self.extensions.failure().filter(|_| on);
        if !on && consent(ui) {
            action = Some(Action::Allow(key.clone()));
        }
        if let Some(failure) = failure
            && failed(ui, failure)
        {
            action = Some(Action::Start(key.clone()));
        }
        if let Some(on) = parts::switch_row(ui, Switch::of(on), &t!("plugins.enabled.vsix")) {
            action = Some(if on {
                Action::Allow(key.clone())
            } else {
                Action::Disable(key.clone())
            });
        }
        if on && failure.is_none() {
            let state = match self.extensions.running(id) {
                Some(true) => State::Running(None),
                None if self.workspace.is_none() => State::NoProject,
                None if self.extensions.stopped() => State::Stopped,
                Some(false) | None => State::Starting,
            };
            action = state.row(ui, key.clone()).or(action);
        }
        parts::value(
            ui,
            &t!("plugins.adds"),
            None,
            &t!("plugins.adds.diagnostics"),
            false,
        );
        parts::value(ui, &t!("plugins.id"), None, id, true);
        let label = t!("plugins.remove.named", name = extension.name);
        if parts::removal(
            ui,
            &t!("plugins.remove.label"),
            &t!("plugins.remove.hint"),
            &label,
        ) {
            action = Some(Action::Remove(key));
        }
        action
    }

    fn plugin_action(&mut self, action: Action, ctx: &Context) {
        match action {
            Action::Choose(plugin) => {
                self.plugins_page.tab = Tab::Installed;
                self.plugins_page.chosen = Some(plugin);
            }
            #[cfg(feature = "marketplace")]
            Action::Open(tab) => self.plugins_page.tab = tab,
            Action::InstallFile => self.extensions.install(ctx),
            Action::Allow(plugin) => match plugin {
                Chosen::Bundled(id) => self.switch_bundled(&id, true),
                Chosen::Extension(id) => {
                    #[cfg(feature = "marketplace")]
                    self.marketplace.disable_vsix();
                    self.extensions.stop();
                    self.extensions.forgive();
                    self.preferences.extension = Some(id);
                }
                #[cfg(feature = "marketplace")]
                Chosen::Catalog(id) => self.allow_catalog_plugin(&id),
            },
            Action::Disable(plugin) => match plugin {
                Chosen::Bundled(id) => self.switch_bundled(&id, false),
                Chosen::Extension(_) => self.extension_off(),
                #[cfg(feature = "marketplace")]
                Chosen::Catalog(id) => self.marketplace.disable(&id),
            },
            Action::Stop(plugin) => match plugin {
                Chosen::Bundled(id) => self.stop_bundled(&id),
                Chosen::Extension(_) => self.extensions.pause(),
                #[cfg(feature = "marketplace")]
                Chosen::Catalog(id) => self.pause_marketplace(&id),
            },
            Action::Start(plugin) => match plugin {
                Chosen::Bundled(id) => self.restart_bundled(&id, ctx),
                Chosen::Extension(_) => self.extensions.forgive(),
                #[cfg(feature = "marketplace")]
                Chosen::Catalog(id) => self.restart_marketplace(&id),
            },
            Action::Remove(plugin) => match plugin {
                Chosen::Bundled(_) => {}
                Chosen::Extension(id) => {
                    if self.preferences.extension.as_ref() == Some(&id) {
                        self.extension_off();
                    }
                    if let Err(error) = self.extensions.remove(&id) {
                        self.status = error.to_string();
                    }
                }
                #[cfg(feature = "marketplace")]
                Chosen::Catalog(id) => self.marketplace.remove(&id),
            },
            #[cfg(feature = "marketplace")]
            Action::Market(request) => self.marketplace.request(request),
        }
        ctx.request_repaint();
    }

    /// Turns the extension from a file off.
    pub(crate) fn extension_off(&mut self) {
        if let Some(id) = self.preferences.extension.take()
            && self.extensions.running(&id).is_some()
        {
            self.extensions.stop();
        }
        self.extensions.forgive();
    }
}

/// The field over a list.
pub(crate) fn search(ui: &mut Ui, text: &mut String, hint: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 11,
            right: 11,
            top: 11,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.add(TextField::search(text).hint(hint));
        });
}

/// Asks whether a program may run. True when the person agreed.
pub(crate) fn consent(ui: &mut Ui) -> bool {
    let message = Message::warning(t!("plugins.consent.text"))
        .title(t!("plugins.consent"))
        .action(ActionButton::secondary(t!("marketplace.allow_run")));
    parts::message(ui, message)
}

/// Says why a plugin does not work. True when the person wants to start it again.
pub(crate) fn failed(ui: &mut Ui, text: &str) -> bool {
    let message = Message::error(text)
        .title(t!("plugins.failed"))
        .action(ActionButton::secondary(t!("elastic_plugin.restart")));
    parts::message(ui, message)
}

/// What a plugin does now, for its details.
pub(crate) enum State {
    /// With the ID of the process, when it is known.
    Running(Option<u32>),
    Starting,
    Stopped,
    NoProject,
}

impl State {
    /// The row with the state and with the button that stops or starts the plugin.
    pub(crate) fn row(&self, ui: &mut Ui, plugin: Chosen) -> Option<Action> {
        let label = t!("plugins.state");
        let (text, color) = match self {
            Self::Running(Some(pid)) => {
                let running = t!("plugins.state.running");
                (format!("{running} · PID {pid}").into(), pal().green)
            }
            Self::Running(None) => (t!("plugins.state.running"), pal().green),
            Self::Starting => (t!("plugins.state.starting"), pal().amber),
            Self::Stopped => (t!("plugins.state.stopped"), pal().muted),
            Self::NoProject => (t!("plugins.state.no_project"), pal().muted),
        };
        let hint = Hint::state(&text, color);
        match self {
            Self::Running(_) => parts::action(ui, &label, hint, &t!("elastic_plugin.stop"))
                .then_some(Action::Stop(plugin)),
            Self::Stopped => parts::action(ui, &label, hint, &t!("plugins.start"))
                .then_some(Action::Start(plugin)),
            Self::Starting | Self::NoProject => {
                crate::preferences::widgets::hint_row(ui, &label, Some(hint), 0.0, |_| {});
                None
            }
        }
    }
}

/// A caption in the details, over a panel or a form.
#[cfg(feature = "marketplace")]
pub(crate) fn title(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(crate::theme::text::HEADING)
            .color(pal().ink),
    );
}
