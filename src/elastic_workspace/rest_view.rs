use crate::elasticsearch::plugin_error;
use crate::plugin_ui::Form;
use egui::Ui;
use neruvik_plugin_api::ui::{Action, Event, Mount, OutputTab, Patch, Unmount, View};
use neruvik_plugin_host::{Client, Error, Status};
use std::sync::mpsc::{self, Receiver, TryRecvError};

const VIEW_ID: &str = "elastic.rest";

type Reply = Result<Update, Error>;

enum Update {
    Snapshot(View),
    Patch(Patch),
}

#[derive(Default)]
pub(super) struct RestView {
    form: Form,
    view: Option<View>,
    generation: Option<u64>,
    locale: String,
    mounted: bool,
    attempted: bool,
    job: Option<Receiver<Reply>>,
    error: Option<String>,
}

impl RestView {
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
        let locale = rust_i18n::locale();
        if self.generation != Some(client.generation()) || self.locale.as_str() != &*locale {
            self.generation = Some(client.generation());
            self.locale = locale.to_string();
            self.reset_mount();
        }
        match status {
            Status::Disabled | Status::Stopped | Status::Failed(_) => {
                self.job = None;
                self.error = None;
                self.view = None;
                self.mounted = false;
            }
            Status::Stopping => {}
            _ if !self.attempted => self.mount(ui, client.clone()),
            _ => {}
        }
        let action = self.poll();
        if let Some(error) = &self.error {
            ui.label(error);
        } else if self.view.is_none() {
            ui.label(match status {
                Status::Failed(error) => plugin_error(error.clone()),
                Status::Disabled => plugin_error(Error::Disabled),
                Status::Stopped => plugin_error(Error::Stopped),
                _ => t!("es.connecting").into_owned(),
            });
        }
        if let Some(view) = &self.view
            && let Some(event) = self.form.show(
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
        if self.job.is_some() || *status == Status::Stopping {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        action
    }

    pub(super) fn output(&mut self, ui: &mut Ui) -> Option<&OutputTab> {
        self.form.output(ui, self.view.as_ref()?)
    }

    pub(super) fn close(&mut self, client: Client) {
        if self.mounted
            && self.generation == Some(client.generation())
            && let Some(view) = &self.view
        {
            let request = Unmount {
                view: view.id.clone(),
                revision: view.revision,
            };
            std::thread::spawn(move || {
                let _ = client.unmount_view(&request);
            });
        }
        self.reset_mount();
        self.view = None;
    }

    fn reset_mount(&mut self) {
        self.job = None;
        self.error = None;
        self.mounted = false;
        self.attempted = false;
    }

    fn mount(&mut self, ui: &Ui, client: Client) {
        self.attempted = true;
        self.send(ui, move |locale| {
            let request = Mount {
                view: VIEW_ID.into(),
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

    fn poll(&mut self) -> Option<Action> {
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
            Err(error) => {
                self.error = Some(plugin_error(error));
                None
            }
        }
    }
}
