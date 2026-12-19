use crate::elasticsearch::plugin_error;
use crate::plugin_ui::Form;
use egui::Ui;
use neruvik_plugin_api::ui::{
    Action, ControlKind, Event, Mount, OutputTab, Patch, Section, Unmount, View,
};
use neruvik_plugin_host::{Client, Error, Status};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Reply = Result<Update, Error>;

enum Update {
    Snapshot(View),
    Patch(Patch),
}

pub(super) struct Region<'a> {
    view: &'a View,
    section: &'a Section,
    pub(super) enabled: bool,
}

impl Region<'_> {
    pub(super) fn tabs(&self) -> &[neruvik_plugin_api::ui::Tab] {
        self.section
            .controls
            .iter()
            .find_map(|control| match &control.kind {
                ControlKind::Tabs { tabs } => Some(tabs.as_slice()),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub(super) fn label(&self, action: &str) -> Option<&str> {
        self.section
            .controls
            .iter()
            .find_map(|control| match &control.kind {
                ControlKind::Button { label } if control.id == action => Some(label.as_str()),
                _ => None,
            })
    }

    pub(super) fn event<const N: usize>(
        &self,
        action: &str,
        fields: [(&str, String); N],
    ) -> Option<Event> {
        if !self.enabled {
            return None;
        }
        self.label(action)?;
        Some(Event {
            view: self.view.id.clone(),
            revision: self.view.revision,
            action: action.into(),
            fields: fields
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        })
    }
}

pub(super) struct PluginView {
    id: &'static str,
    form: Form,
    view: Option<View>,
    generation: Option<u64>,
    locale: String,
    mounted: bool,
    attempted: bool,
    job: Option<Receiver<Reply>>,
    error: Option<String>,
}

impl PluginView {
    pub(super) fn new(id: &'static str) -> Self {
        Self {
            id,
            form: Form::default(),
            view: None,
            generation: None,
            locale: String::new(),
            mounted: false,
            attempted: false,
            job: None,
            error: None,
        }
    }

    pub(super) fn set_query(&mut self, method: String, path: String, body: String) {
        self.form.set("method", method);
        self.form.set("path", path);
        self.form.set("body", body);
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        client: &Client,
        status: &Status,
        busy: bool,
    ) -> Option<Action> {
        self.show_with(ui, client, status, busy, |form, ui, view, enabled| {
            form.show(ui, view, enabled)
        })
    }

    pub(super) fn show_regions(
        &mut self,
        ui: &mut Ui,
        client: &Client,
        status: &Status,
        busy: bool,
        mut render: impl FnMut(&mut Ui, &str, &Region<'_>) -> Option<Event>,
    ) -> Option<Action> {
        self.show_with(ui, client, status, busy, |_, ui, view, enabled| {
            let mut action = None;
            for section in &view.sections {
                for control in &section.controls {
                    if let ControlKind::Region { source } = &control.kind {
                        let region = Region {
                            view,
                            section,
                            enabled: enabled && action.is_none(),
                        };
                        let next = ui
                            .push_id((&view.id, &control.id), |ui| render(ui, source, &region))
                            .inner;
                        action = action.or(next);
                    }
                }
            }
            action
        })
    }

    pub(super) fn show_with(
        &mut self,
        ui: &mut Ui,
        client: &Client,
        status: &Status,
        busy: bool,
        render: impl FnOnce(&mut Form, &mut Ui, &View, bool) -> Option<Event>,
    ) -> Option<Action> {
        let locale = rust_i18n::locale();
        if self.generation != Some(client.generation()) {
            self.generation = Some(client.generation());
            self.reset_mount();
        }
        if self.locale.as_str() != &*locale {
            self.release(client.clone());
            self.locale = locale.to_string();
            self.reset_mount();
        }
        match status {
            Status::Disabled | Status::Stopped | Status::Failed(_) => {
                self.job = None;
                self.error = None;
                self.mounted = false;
                // Keep editable widgets mounted while the worker is stopped so egui keeps
                // their focus and selection. Actions stay disabled until a fresh mount.
                if *status == Status::Disabled {
                    self.view = None;
                }
            }
            Status::Stopping => {}
            _ if !self.attempted => self.mount(ui, client.clone()),
            _ => {}
        }
        let action = self.poll(client);
        if let Some(error) = &self.error {
            ui.label(error);
        } else {
            let status_message = match status {
                Status::Failed(error) => Some(plugin_error(error.clone())),
                Status::Disabled => Some(plugin_error(Error::Disabled)),
                Status::Stopped => Some(plugin_error(Error::Stopped)),
                _ if self.view.is_none() => Some(t!("es.connecting").into_owned()),
                _ => None,
            };
            if let Some(message) = status_message {
                ui.label(message);
            }
        }
        if let Some(view) = &self.view
            && let Some(event) = render(
                &mut self.form,
                ui,
                view,
                self.mounted
                    && self.job.is_none()
                    && action.is_none()
                    && !busy
                    && matches!(status, Status::Running { .. }),
            )
        {
            self.send_event(ui, client.clone(), event);
        }
        if self.job.is_some()
            || *status == Status::Stopping
            || (!self.attempted && matches!(status, Status::Running { .. }))
        {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        action
    }

    pub(super) fn output(&mut self, ui: &mut Ui) -> Option<&OutputTab> {
        self.form.output(ui, self.view.as_ref()?)
    }

    pub(super) fn close(&mut self, client: Client) {
        self.release(client);
        self.reset_mount();
        self.view = None;
    }

    fn release(&mut self, client: Client) {
        if self.generation == Some(client.generation()) {
            let job = self.job.take();
            let mounted = self
                .view
                .as_ref()
                .filter(|_| self.mounted)
                .map(|view| Unmount {
                    view: view.id.clone(),
                    revision: view.revision,
                });
            if job.is_none() && mounted.is_none() {
                return;
            }
            std::thread::spawn(move || {
                let updated = job
                    .and_then(|job| job.recv().ok()?.ok())
                    .and_then(|update| match update {
                        Update::Snapshot(view) => Some(view),
                        Update::Patch(patch) => patch.replacement,
                    })
                    .map(|view| Unmount {
                        view: view.id,
                        revision: view.revision,
                    });
                if let Some(request) = updated.or(mounted) {
                    let _ = client.unmount_view(&request);
                }
            });
        }
    }

    fn reset_mount(&mut self) {
        self.job = None;
        self.error = None;
        self.mounted = false;
        self.attempted = false;
    }

    fn mount(&mut self, ui: &Ui, client: Client) {
        self.attempted = true;
        let id = self.id;
        self.send(ui, move |locale| {
            let request = Mount {
                view: id.into(),
                locale: locale.into(),
            };
            client.mount_view(&request).map(Update::Snapshot)
        });
    }

    fn send_event(&mut self, ui: &Ui, client: Client, event: Event) {
        self.error = None;
        self.send(ui, move |locale| {
            client.view_event(&event, locale).map(Update::Patch)
        });
    }

    fn send(&mut self, ui: &Ui, call: impl FnOnce(&str) -> Reply + Send + 'static) {
        let ctx = ui.ctx().clone();
        let locale = rust_i18n::locale();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(call(&locale));
            ctx.request_repaint();
        });
        self.job = Some(rx);
    }

    fn poll(&mut self, client: &Client) -> Option<Action> {
        let reply = match self.job.as_ref()?.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Disconnected) => Err(Error::Failed),
            Err(TryRecvError::Empty) => return None,
        };
        self.job = None;
        match reply {
            Ok(Update::Snapshot(view)) => {
                self.form.update(&view);
                self.view = Some(view);
                self.mounted = true;
                None
            }
            Ok(Update::Patch(patch)) => {
                if let Some(view) = patch.replacement {
                    self.form.update(&view);
                    self.view = Some(view);
                }
                patch.action
            }
            Err(Error::StaleView) => {
                self.release(client.clone());
                self.reset_mount();
                None
            }
            Err(Error::Busy | Error::Stopping) if !self.mounted => {
                self.reset_mount();
                None
            }
            Err(error) => {
                self.error = Some(plugin_error(error));
                None
            }
        }
    }
}
