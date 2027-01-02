use super::Form;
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

pub(crate) struct Region<'a> {
    view: &'a View,
    section: &'a Section,
    pub(crate) enabled: bool,
}

impl Region<'_> {
    pub(crate) fn tabs(&self) -> &[neruvik_plugin_api::ui::Tab] {
        self.section
            .controls
            .iter()
            .find_map(|control| match &control.kind {
                ControlKind::Tabs { tabs } => Some(tabs.as_slice()),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub(crate) fn label(&self, action: &str) -> Option<&str> {
        self.buttons()
            .find_map(|(id, label)| (id == action).then_some(label))
    }

    pub(crate) fn buttons(&self) -> impl Iterator<Item = (&str, &str)> {
        self.section
            .controls
            .iter()
            .filter_map(|control| match &control.kind {
                ControlKind::Button { label } => Some((control.id.as_str(), label.as_str())),
                _ => None,
            })
    }

    pub(crate) fn event<const N: usize>(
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

pub(crate) struct PluginView {
    id: String,
    error_message: fn(&Error) -> String,
    loading_key: &'static str,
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
    pub(crate) fn new(
        id: &str,
        error_message: fn(&Error) -> String,
        loading_key: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            error_message,
            loading_key,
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

    /// Makes the paths of the panel relative to this project.
    #[cfg(feature = "marketplace")]
    pub(crate) fn in_project(mut self, root: std::path::PathBuf) -> Self {
        self.form.root = root;
        self
    }

    pub(crate) fn field(&self, name: &str) -> Option<&str> {
        self.form.fields.get(name).map(String::as_str)
    }

    pub(crate) fn set_query(&mut self, method: String, path: String, body: String) {
        self.form.set("method", method);
        self.form.set("path", path);
        self.form.set("body", body);
    }

    pub(crate) fn show(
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

    pub(crate) fn show_regions(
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

    pub(crate) fn show_with(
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
                Status::Failed(error) => Some((self.error_message)(error)),
                Status::Disabled => Some((self.error_message)(&Error::Disabled)),
                Status::Stopped => Some((self.error_message)(&Error::Stopped)),
                _ if self.view.is_none() => Some(t!(self.loading_key).into_owned()),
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

    pub(crate) fn output(&mut self, ui: &mut Ui, name: &str) -> Option<(&OutputTab, egui::Id)> {
        self.form.output(ui, name, self.view.as_ref()?)
    }

    pub(crate) fn close(&mut self, client: Client) {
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
        let id = self.id.clone();
        self.send(ui, move |locale| {
            let request = Mount {
                view: id,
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
                self.form.mount(&view);
                self.view = Some(view);
                self.mounted = true;
                None
            }
            Ok(Update::Patch(patch)) => {
                if let Some(view) = patch.replacement {
                    self.form.answer(&view);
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
                self.error = Some((self.error_message)(&error));
                None
            }
        }
    }
}
