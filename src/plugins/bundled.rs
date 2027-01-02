//! The plugins that come with Neruvik.

use super::parts::{self, Head, Row, Switch, Tone};
use super::{Action, Chosen, State, failed};
use crate::button::ActionButton;
use crate::preferences::widgets::{Hint, hint_row};
use crate::{App, Context, Ui, native_plugins, pal};
use neruvik_plugin_api::Permission;
use neruvik_plugin_host::{BundledPlugin, Error, Status};

struct Bundled {
    id: String,
    name: String,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Elastic,
    Http,
    Language,
    Framework(neruvik_framework::Kind),
    Target,
    Debugger,
    Watch,
    /// What runs the debuggers.
    Adapters,
    Discovery,
    Engine(neruvik_database::Kind),
}

const WSL: &str = "neruvik.wsl";

impl Kind {
    /// The editor needs it, so it has no switch.
    fn always_on(self) -> bool {
        matches!(
            self,
            Self::Watch | Self::Adapters | Self::Discovery | Self::Engine(_)
        )
    }

    fn about(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Elastic => t!("plugins.about.elastic"),
            Self::Http => t!("plugins.about.http"),
            Self::Language => t!("plugins.about.language"),
            Self::Framework(_) => t!("plugins.about.framework"),
            Self::Target => t!("plugins.about.target"),
            Self::Debugger => t!("plugins.about.debugger"),
            Self::Watch => t!("plugins.about.watch"),
            Self::Adapters => t!("plugins.about.debugger_core"),
            Self::Discovery => t!("plugins.about.discovery"),
            Self::Engine(_) => t!("plugins.about.engine"),
        }
    }

    fn adds(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Elastic => t!("plugins.adds.elastic"),
            Self::Http => t!("plugins.adds.http"),
            Self::Language => t!("plugins.adds.language"),
            Self::Framework(_) => t!("plugins.adds.framework"),
            Self::Target => t!("plugins.adds.targets"),
            Self::Debugger => t!("plugins.adds.debuggers"),
            Self::Watch => t!("plugins.adds.watch"),
            Self::Adapters => t!("plugins.adds.debugger_core"),
            Self::Discovery => t!("plugins.adds.discovery"),
            Self::Engine(_) => t!("plugins.adds.engine"),
        }
    }

    /// What its worker may use.
    fn permissions(self) -> &'static [Permission] {
        match self {
            Self::Elastic => BundledPlugin::elastic().permissions(),
            Self::Http => native_plugins::http_registration().permissions(),
            Self::Watch => native_plugins::watch_registration().permissions(),
            Self::Discovery => native_plugins::framework_registration().permissions(),
            Self::Engine(kind) => crate::database::plugin::registration(kind).permissions(),
            Self::Language
            | Self::Framework(_)
            | Self::Target
            | Self::Debugger
            | Self::Adapters => &[],
        }
    }
}

/// Permissions in words, one after another.
fn permission_list(permissions: &[Permission]) -> String {
    let names: Vec<_> = permissions
        .iter()
        .map(|permission| match permission {
            Permission::Network => t!("plugins.permission.network"),
            Permission::WorkspaceRead => t!("plugins.permission.read"),
            Permission::WorkspaceWrite => t!("plugins.permission.write"),
            Permission::ConnectionCredentials => t!("plugins.permission.credentials"),
        })
        .collect();
    let list = names.join(", ").to_lowercase();
    // The list starts like a sentence.
    let mut letters = list.chars();
    letters
        .next()
        .map_or_default(|first| first.to_uppercase().chain(letters).collect())
}

/// Why the worker of a bundled plugin does not work, in words.
fn problem(error: &Error) -> String {
    match error {
        Error::Manifest(error) => native_plugins::manifest_error(*error),
        Error::Missing | Error::Installation | Error::Incompatible => {
            t!("targets.error.plugin_installation").into_owned()
        }
        _ => t!("plugins.worker_ended").into_owned(),
    }
}

/// WSL is a part of Windows. Asked as run targets see the system, which tests can change.
fn unavailable(id: &str) -> bool {
    id == WSL && crate::run_targets::this_system().0 != neruvik_plugin_api::targets::Os::Windows
}

impl App {
    fn bundled_plugins(&self) -> Vec<Bundled> {
        let plugin = |id: &str, name: String, kind| Bundled {
            id: id.to_owned(),
            name,
            kind,
        };
        let http = neruvik_http::transport::PLUGIN_ID;
        let mut plugins = vec![plugin(
            http,
            t!("sidebar.plugins.http").into_owned(),
            Kind::Http,
        )];
        if self.elastic_fixture {
            plugins.push(plugin(
                neruvik_plugin_api::ELASTIC_ID,
                "Elasticsearch".into(),
                Kind::Elastic,
            ));
        }
        plugins.extend(
            native_plugins::languages::bundled()
                .map(|one| plugin(&one.id, t!(&one.name_key).into_owned(), Kind::Language)),
        );
        plugins.extend(
            [
                neruvik_framework::Kind::Symfony,
                neruvik_framework::Kind::Vercube,
            ]
            .map(|kind| plugin(kind.id(), kind.name().into(), Kind::Framework(kind))),
        );
        plugins.extend(
            self.target_plugins
                .bundled()
                .map(|(id, name)| plugin(id, name.into(), Kind::Target)),
        );
        plugins.extend(
            self.debug_plugins
                .bundled()
                .map(|(id, name)| plugin(id, name.into(), Kind::Debugger)),
        );
        plugins.push(plugin(
            &neruvik_watch::identity().id,
            t!("watch.name").into_owned(),
            Kind::Watch,
        ));
        plugins.push(plugin(
            &neruvik_debugger::identity().id,
            t!("plugins.debugger").into_owned(),
            Kind::Adapters,
        ));
        plugins.push(plugin(
            &neruvik_framework::identity().id,
            t!("plugins.discovery").into_owned(),
            Kind::Discovery,
        ));
        plugins.extend(
            neruvik_database::Kind::ENGINES
                .into_iter()
                .filter(|kind| crate::database::plugin::enabled(*kind))
                // One from a catalog takes its place, and has a switch.
                .filter(|kind| !self.engine_from_catalog(*kind))
                .map(|kind| plugin(kind.plugin_id(), kind.title().into(), Kind::Engine(kind))),
        );
        plugins
    }

    #[cfg_attr(
        not(feature = "marketplace"),
        expect(clippy::unused_self, reason = "only the Marketplace installs engines")
    )]
    fn engine_from_catalog(&self, kind: neruvik_database::Kind) -> bool {
        #[cfg(feature = "marketplace")]
        return self.marketplace.has_installed(kind.plugin_id());
        #[cfg(not(feature = "marketplace"))]
        {
            let _ = kind;
            false
        }
    }

    fn bundled_switch(&self, plugin: &Bundled) -> Switch {
        if plugin.kind.always_on() {
            Switch::Locked
        } else if unavailable(&plugin.id) {
            Switch::Unavailable
        } else if plugin.kind == Kind::Elastic {
            Switch::of(self.preferences.elasticsearch_enabled)
        } else {
            let mut disabled = self.preferences.disabled_plugins.iter();
            Switch::of(!disabled.any(|id| *id == plugin.id))
        }
    }

    /// What its worker does now. None when it has none, or when that tells nothing here.
    fn bundled_status(&self, plugin: &Bundled) -> Option<Status> {
        let host = match plugin.kind {
            Kind::Elastic => &self.elastic_host,
            Kind::Http => &self.http_host,
            Kind::Adapters => &self.debugger_host,
            Kind::Discovery => &self.framework_host,
            Kind::Engine(kind) => self.db.engine_host(kind),
            Kind::Target if unavailable(&plugin.id) => return None,
            Kind::Target => return self.target_plugins.status(&plugin.id),
            Kind::Debugger => return self.debug_plugins.status(&plugin.id),
            Kind::Language | Kind::Framework(_) | Kind::Watch => return None,
        };
        host.inspect();
        Some(host.status())
    }

    /// Why a bundled plugin does not work.
    fn bundled_problem(&self, plugin: &Bundled, status: Option<&Status>) -> Option<String> {
        if plugin.kind == Kind::Watch {
            return self.watch.problem();
        }
        let Some(Status::Failed(error)) = status else {
            return None;
        };
        Some(if plugin.kind == Kind::Elastic {
            crate::elasticsearch::plugin_error(error.clone())
        } else {
            problem(error)
        })
    }

    pub(super) fn bundled_rows(&self) -> Vec<Row<Chosen>> {
        self.bundled_plugins()
            .into_iter()
            .map(|plugin| {
                let switch = self.bundled_switch(&plugin);
                let status = self.bundled_status(&plugin);
                let wrong = self.bundled_problem(&plugin, status.as_ref()).is_some();
                let detail = match (switch, &status) {
                    _ if wrong => t!("plugins.state.failed"),
                    (Switch::Locked, _) => t!("plugins.always_on"),
                    (Switch::Unavailable, _) => t!("plugins.only_windows"),
                    (Switch::On, Some(Status::Running { .. })) => t!("plugins.state.running"),
                    _ => plugin.kind.adds(),
                };
                Row {
                    key: Chosen::Bundled(plugin.id),
                    name: plugin.name,
                    detail: detail.into_owned(),
                    tone: if wrong { Tone::Wrong } else { Tone::Quiet },
                    switch: Some(switch),
                    note: String::new(),
                    dim: switch == Switch::Unavailable,
                }
            })
            .collect()
    }

    pub(super) fn bundled_details(&self, ui: &mut Ui, id: &str) -> Option<Action> {
        let mut plugins = self.bundled_plugins().into_iter();
        let plugin = plugins.find(|plugin| plugin.id == id)?;
        let key = || Chosen::Bundled(plugin.id.clone());
        let status = self.bundled_status(&plugin);
        let mut meta = t!("plugins.bundled").into_owned();
        if let Some(
            Status::Running { version, .. }
            | Status::Idle {
                version: Some(version),
            },
        ) = &status
        {
            meta = format!("{meta} · {}", t!("plugins.version", version = version));
        }
        Head {
            name: &plugin.name,
            meta: &meta,
            about: &plugin.kind.about(),
            button: None,
        }
        .show(ui);
        let mut action = None;
        if let Some(problem) = self.bundled_problem(&plugin, status.as_ref())
            && failed(ui, &problem)
        {
            action = Some(Action::Start(key()));
        }
        let switch = self.bundled_switch(&plugin);
        let hint = match switch {
            Switch::Locked => t!("plugins.always_on.hint"),
            Switch::Unavailable => t!("plugins.only_windows"),
            Switch::On | Switch::Off => t!("plugins.enabled.hint"),
        };
        if let Some(on) = parts::switch_row(ui, switch, &hint) {
            action = Some(if on {
                Action::Allow(key())
            } else {
                Action::Disable(key())
            });
        }
        if switch == Switch::On || switch == Switch::Locked {
            action = self.bundled_state(ui, &plugin, status.as_ref()).or(action);
        }
        parts::value(ui, &t!("plugins.adds"), None, &plugin.kind.adds(), false);
        let permissions = plugin.kind.permissions();
        if !permissions.is_empty() {
            let list = permission_list(permissions);
            parts::value(ui, &t!("plugins.permissions"), None, &list, false);
        }
        let with = t!("plugins.updates.bundled");
        parts::value(ui, &t!("plugins.updates"), None, &with, false);
        action
    }

    /// The row with what the plugin does now.
    fn bundled_state(
        &self,
        ui: &mut Ui,
        plugin: &Bundled,
        status: Option<&Status>,
    ) -> Option<Action> {
        let key = || Chosen::Bundled(plugin.id.clone());
        let label = t!("plugins.state");
        let (text, color) = match (plugin.kind, status) {
            (Kind::Watch, _) => {
                if self.watch.problem().is_some() {
                    return None;
                }
                (self.watch.summary(), pal().green)
            }
            (Kind::Framework(kind), _) => {
                let mut found = self.workspace.as_ref()?.plugins.iter();
                if found.any(|one| one.kind.id() == kind.id()) {
                    (t!("plugins.framework.found").into_owned(), pal().green)
                } else {
                    (t!("plugins.framework.missing").into_owned(), pal().muted)
                }
            }
            (_, None | Some(Status::Failed(_) | Status::Disabled)) => return None,
            (_, Some(Status::Running { pid, .. })) => (
                format!("{} · PID {pid}", t!("plugins.state.running")),
                pal().green,
            ),
            (_, Some(Status::Idle { .. })) => (t!("plugins.state.idle").into_owned(), pal().muted),
            (_, Some(Status::Starting)) => (t!("plugins.state.starting").into_owned(), pal().amber),
            (_, Some(Status::Stopping)) => (t!("plugins.state.stopping").into_owned(), pal().amber),
            (_, Some(Status::Stopped)) => return State::Stopped.row(ui, key()),
        };
        // Only Elasticsearch keeps connections that a person may want to end by hand.
        let stops = plugin.kind == Kind::Elastic && status != Some(&Status::Stopping);
        let height = if stops { 32.0 } else { 0.0 };
        let mut action = None;
        hint_row(ui, &label, Some(Hint::state(&text, color)), height, |ui| {
            if !stops {
                return;
            }
            if ui
                .add(ActionButton::secondary(t!("elastic_plugin.restart")))
                .clicked()
            {
                action = Some(Action::Start(key()));
            }
            if ui
                .add(ActionButton::secondary(t!("elastic_plugin.stop")))
                .clicked()
            {
                action = Some(Action::Stop(key()));
            }
        });
        action
    }

    /// Turns a bundled plugin on or off in all projects. The caller saves the preferences.
    pub(crate) fn switch_bundled(&mut self, id: &str, on: bool) {
        if id == neruvik_plugin_api::ELASTIC_ID {
            self.enable_elastic(on);
            return;
        }
        let disabled = &mut self.preferences.disabled_plugins;
        disabled.retain(|other| other != id);
        if !on {
            disabled.push(id.to_owned());
        }
        self.configure_plugins();
        // Frameworks and the HTTP client bring run configurations.
        self.detect_soon();
    }

    pub(super) fn stop_bundled(&mut self, id: &str) {
        if id == neruvik_plugin_api::ELASTIC_ID {
            self.note_pending_elastic_write();
            self.elastic_host.stop();
        }
    }

    pub(super) fn restart_bundled(&mut self, id: &str, ctx: &Context) {
        let kind = self
            .bundled_plugins()
            .into_iter()
            .find(|plugin| plugin.id == id)
            .map(|plugin| plugin.kind);
        match kind {
            Some(Kind::Elastic) => {
                self.note_pending_elastic_write();
                self.elastic_host.restart();
            }
            Some(Kind::Http) => self.http_host.restart(),
            Some(Kind::Adapters) => self.debugger_host.restart(),
            Some(Kind::Discovery) => self.framework_host.restart(),
            Some(Kind::Engine(kind)) => self.db.restart_engine(kind),
            Some(Kind::Target) => self.target_plugins.restart(id),
            Some(Kind::Debugger) => self.debug_plugins.restart(id),
            Some(Kind::Watch) => self.start_watch_again(ctx),
            Some(Kind::Language | Kind::Framework(_)) | None => {}
        }
    }
}
