use super::{App, Page, Panel, auth_label, card, copyable_text, field, primary, section_title};
use crate::button::ActionButton;
use crate::drop_down::DropDown;
use crate::elasticsearch::{self, Auth, Config, HttpResponse};
use crate::message::Message;
use crate::workspace;
use egui::{Context, RichText, Ui};
use serde_json::Value;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub(super) struct Test {
    job: Option<Receiver<Result<HttpResponse, String>>>,
    result: Option<Result<HttpResponse, String>>,
}

impl Test {
    pub(super) fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => Err(t!("es.job_lost").into_owned()),
            Err(TryRecvError::Empty) => return,
        };
        self.job = None;
        self.result = Some(result);
    }

    fn start(&mut self, ctx: &Context, client: elasticsearch::Client, panel: &Panel, root: &Path) {
        let config = panel.draft.clone();
        let secret = panel.secret.clone();
        let environment = panel.environment.clone();
        let root = root.to_path_buf();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.result = None;
        std::thread::spawn(move || {
            let result = (|| {
                validate(&config)?;
                let secret = proposed_secret(&config, &root, &environment, &secret)?;
                elasticsearch::request_with_headers(
                    &client,
                    &config,
                    secret.as_deref(),
                    &reqwest::Method::GET,
                    "/",
                    "",
                )
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn show(&self, ui: &mut Ui) {
        card(ui, |ui| {
            section_title(ui, &t!("es.connection.test"));
            match &self.result {
                Some(Ok(response)) => test_response(ui, response),
                Some(Err(error)) => {
                    Message::error(error)
                        .title(t!("es.connection.failed"))
                        .show(ui);
                }
                None if self.job.is_some() => {
                    ui.spinner();
                    ui.label(t!("es.connecting"));
                }
                None => {
                    ui.label(t!("es.connection.test_hint"));
                }
            }
        });
    }
}

fn test_response(ui: &mut Ui, response: &HttpResponse) {
    let identity = serde_json::from_str::<Value>(&response.body).unwrap_or_default();
    let version = identity["version"]["number"].as_str();
    let cluster = identity["cluster_name"].as_str();
    if response.success() && version.is_some() && cluster.is_some() {
        let code = format!("HTTP {}", response.code);
        Message::success(code)
            .title(t!("es.connection.connected"))
            .show(ui);
    } else {
        let mut text = format!("HTTP {}", response.code);
        if response.success() {
            text = format!("{}\n{text}", t!("es.connection.identity_missing"));
        }
        Message::error(text)
            .title(t!("es.connection.failed"))
            .show(ui);
    }
    if let Some((version, cluster)) = version.zip(cluster) {
        ui.label(RichText::new(format!("{cluster} · Elasticsearch {version}")).strong());
    }
    copyable_text(ui, "es-connection-test-response", &response.body);
}

#[derive(Clone, Copy)]
enum Action {
    Test,
    Save,
}

impl Panel {
    fn connection_form(&mut self, ui: &mut Ui, busy: bool) -> Option<Action> {
        card(ui, |ui| {
            section_title(ui, &t!("es.connection.title"));
            ui.add_enabled_ui(!busy, |ui| self.connection_fields(ui));
            ui.horizontal_wrapped(|ui| {
                let test = ui
                    .add_enabled(!busy, ActionButton::secondary(t!("es.connection.test")))
                    .clicked();
                let save = ui
                    .add_enabled_ui(!busy, |ui| primary(ui, &t!("es.connection.save")))
                    .inner
                    .clicked();
                if test {
                    Some(Action::Test)
                } else {
                    save.then_some(Action::Save)
                }
            })
            .inner
        })
    }

    fn connection_fields(&mut self, ui: &mut Ui) {
        ui.label(t!("es.connection.address"));
        let mut changed = ui
            .add(field(
                &mut self.draft.url,
                "http://localhost:9200",
                f32::INFINITY,
            ))
            .changed();
        ui.label(t!("es.connection.ca_file"));
        changed |= ui
            .add(field(
                &mut self.draft.ca_file,
                &t!("es.connection.ca_hint"),
                f32::INFINITY,
            ))
            .changed();
        ui.label(t!("es.connection.auth"));
        let previous = self.draft.auth;
        let options = [Auth::None, Auth::Basic, Auth::ApiKey].map(|auth| (auth, auth_label(auth)));
        DropDown::new(t!("es.connection.auth"), options)
            .width(ui.available_width())
            .show(ui, &mut self.draft.auth);
        if self.draft.auth != previous {
            changed = true;
            self.secret.clear();
        }
        if self.draft.auth == Auth::Basic {
            ui.label(t!("es.connection.username"));
            changed |= ui
                .add(field(&mut self.draft.username, "", f32::INFINITY))
                .changed();
        }
        if self.draft.auth != Auth::None {
            let label = if self.draft.auth == Auth::Basic {
                t!("es.connection.password")
            } else {
                t!("es.connection.auth_api_key")
            };
            ui.label(label);
            changed |= ui
                .add(
                    field(
                        &mut self.secret,
                        &t!("es.connection.secret_hint"),
                        f32::INFINITY,
                    )
                    .secret(true),
                )
                .changed();
        }
        if changed {
            self.connection.result = None;
            self.status.clear();
        }
    }
}

fn validate(config: &Config) -> Result<(), String> {
    let url = elasticsearch::endpoint(&config.url, "/")?;
    config.ca_path(&url)?;
    if config.auth != Auth::None {
        elasticsearch::check_transport(&url)?;
    }
    if config.auth == Auth::Basic && config.username.trim().is_empty() {
        return Err(t!("es.error.username").into_owned());
    }
    Ok(())
}

fn proposed_secret(
    config: &Config,
    root: &Path,
    environment: &str,
    secret: &str,
) -> Result<Option<String>, String> {
    if config.auth == Auth::None {
        return Ok(None);
    }
    if !secret.is_empty() {
        return Ok(Some(secret.to_owned()));
    }
    elasticsearch::read_secret(config, root, environment)
}

impl App {
    pub(super) fn elastic_connection_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let busy = panel.connection.job.is_some();
        let action = if ui.available_width() >= 680.0 {
            ui.columns(2, |cols| {
                let action = panel.connection_form(&mut cols[0], busy);
                panel.connection.show(&mut cols[1]);
                action
            })
        } else {
            let action = panel.connection_form(ui, busy);
            panel.connection.show(ui);
            action
        };
        match action {
            Some(Action::Test) => self.check_elastic(ctx),
            Some(Action::Save) => match self.save_elastic_connection() {
                Ok(()) => self.show_saved_elastic(ctx),
                Err(error) => self.elastic_workspace.status = error,
            },
            None => {}
        }
    }

    fn show_saved_elastic(&mut self, ctx: &Context) {
        let environment = self.elastic_workspace.environment.clone();
        self.select_elastic_environment(environment, ctx);
        self.elastic_workspace.page = Page::Overview;
    }

    /// Gets the settings ready for the dialog of a source, as they are saved.
    pub(crate) fn prepare_elastic_form(&mut self, ctx: &Context) {
        if self.elastic_workspace.environment != self.environment {
            self.select_elastic_environment(self.environment.clone(), ctx);
            return;
        }
        let saved = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.settings.elasticsearch.get(&self.environment));
        let panel = &mut self.elastic_workspace;
        panel.draft = saved.cloned().unwrap_or_default();
        panel.secret.clear();
        panel.connection = Test::default();
    }

    /// The settings of the connection in the dialog of a source.
    pub(crate) fn elastic_fields(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let busy = self.elastic_checking();
        let panel = &mut self.elastic_workspace;
        ui.add_enabled_ui(!busy, |ui| panel.connection_fields(ui));
    }

    pub(crate) fn elastic_checking(&self) -> bool {
        self.elastic_workspace.connection.job.is_some()
    }

    /// What the last check found: the cluster and its version, or why there is none.
    pub(crate) fn elastic_checked(&self) -> Option<Result<String, String>> {
        let response = match self.elastic_workspace.connection.result.as_ref()? {
            Ok(response) => response,
            Err(error) => return Some(Err(error.clone())),
        };
        let identity = serde_json::from_str::<Value>(&response.body).unwrap_or_default();
        let version = identity["version"]["number"].as_str();
        Some(match version {
            Some(version) if response.success() => Ok(format!("Elasticsearch {version}")),
            _ if response.success() => Err(t!("es.connection.identity_missing").into_owned()),
            _ => Err(format!("HTTP {}\n{}", response.code, response.body)),
        })
    }

    /// The version of the cluster of this environment, once its workspace has read it.
    pub(crate) fn elastic_version(&self) -> Option<String> {
        let panel = &self.elastic_workspace;
        let version = panel.dashboard.version.as_ref()?;
        (panel.environment == self.environment).then(|| version.clone())
    }

    pub(crate) fn check_elastic(&mut self, ctx: &Context) {
        let panel = &mut self.elastic_workspace;
        let Some(workspace) = &self.workspace else {
            return;
        };
        if let Err(error) = require_current_auth(workspace, panel) {
            panel.connection.result = Some(Err(error));
            return;
        }
        let mut connection = std::mem::take(&mut panel.connection);
        connection.start(ctx, self.elastic_host.client(), panel, workspace.root());
        panel.connection = connection;
    }

    pub(crate) fn save_elastic(&mut self, ctx: &Context) -> Result<(), String> {
        self.save_elastic_connection()?;
        self.show_saved_elastic(ctx);
        Ok(())
    }

    fn save_elastic_connection(&mut self) -> Result<(), String> {
        let panel = &mut self.elastic_workspace;
        let workspace = self
            .workspace
            .as_mut()
            .ok_or_else(|| t!("es.error.open_project").into_owned())?;
        validate(&panel.draft)?;
        require_current_auth(workspace, panel)?;
        let mut settings = workspace.settings.clone();
        settings
            .elasticsearch
            .insert(panel.environment.clone(), panel.draft.clone());
        let mut trust = workspace.trust.clone();
        let environment = &panel.environment;
        let path = panel.draft.ca_file.trim();
        if path.is_empty() {
            trust.elastic_ca.remove(environment);
        } else {
            trust.elastic_ca.insert(
                environment.clone(),
                crate::trust::ElasticCa {
                    origin: elasticsearch::origin(&panel.draft.url)?,
                    path: path.to_owned(),
                },
            );
        }
        let write = || {
            let root = workspace.root();
            let config = root.join(".neruvik/config.json");
            if workspace.trust == trust {
                return workspace::write_json(&config, &settings)
                    .map_err(|error| error.to_string());
            }
            let store = crate::trust::path()
                .ok_or_else(|| t!("permission.no_settings_folder").into_owned())?;
            crate::trust::save(&store, root, &trust).map_err(|error| error.to_string())?;
            if let Err(error) = workspace::write_json(&config, &settings) {
                crate::trust::save(&store, root, &workspace.trust).map_err(|rollback| {
                    t!(
                        "es.connection.ca_rollback",
                        error = error,
                        rollback = rollback
                    )
                    .into_owned()
                })?;
                return Err(error.to_string());
            }
            Ok(())
        };
        if panel.draft.auth != Auth::None && !panel.secret.is_empty() {
            let entry = elasticsearch::entry(workspace.root(), &panel.environment)?;
            let previous = match entry.get_password() {
                Ok(previous) => Some(previous),
                Err(keyring::Error::NoEntry) => None,
                Err(error) => return Err(error.to_string()),
            };
            elasticsearch::save_secret(
                workspace.root(),
                &panel.environment,
                &panel.draft.url,
                &panel.secret,
            )?;
            if let Err(error) = write() {
                let rollback = match previous {
                    Some(previous) => entry.set_password(&previous),
                    None => entry.delete_credential(),
                };
                return match rollback {
                    Ok(()) => Err(error),
                    Err(rollback) => {
                        Err(
                            t!("es.connection.rollback", error = error, rollback = rollback)
                                .into_owned(),
                        )
                    }
                };
            }
        } else {
            proposed_secret(&panel.draft, workspace.root(), &panel.environment, "")?;
            write()?;
        }
        workspace.trust = trust;
        workspace.settings = settings;
        Ok(())
    }
}

fn require_current_auth(workspace: &crate::Workspace, panel: &Panel) -> Result<(), String> {
    if panel.draft.auth == Auth::None
        || !panel.secret.is_empty()
        || workspace
            .settings
            .elasticsearch
            .get(&panel.environment)
            .is_some_and(|config| config.auth == panel.draft.auth)
    {
        Ok(())
    } else {
        Err(t!("elasticsearch.error.no_credentials").into_owned())
    }
}
