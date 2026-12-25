use super::transfer::{self, Prepared};
use crate::plugin_ui::panel::PluginView;
use crate::run_targets::plugins::SharedHost;
use egui::Ui;
use neruvik_plugin_api::ui::{self, ControlKind};
use neruvik_plugin_host::{Error, Host, Status};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub(super) struct ActiveSdk {
    // Drop the host before removing the staged executable.
    host: SharedHost,
    pub package: Prepared,
    panel: Option<PluginView>,
    rejected_action: bool,
    root: PathBuf,
}

impl ActiveSdk {
    pub fn start(host: Host, package: Prepared, root: &Path) -> Result<Self, Error> {
        host.client().start(&rust_i18n::locale())?;
        Ok(Self {
            host: Arc::new(Mutex::new(host)),
            package,
            panel: None,
            rejected_action: false,
            root: root.to_path_buf(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Host> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The host, for threads that ask the worker about run targets.
    pub fn shared_host(&self) -> SharedHost {
        Arc::clone(&self.host)
    }

    pub fn stop(&self) {
        self.lock().stop();
    }

    pub fn stopped(&self) -> bool {
        self.lock().status() == Status::Stopped
    }

    pub fn retire(self) {
        self.stop();
        std::thread::spawn(move || drop(self));
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let status = self.lock().status();
        match &status {
            Status::Starting => ui.label(t!("marketplace.native_starting")),
            Status::Running { .. } => ui.label(t!("marketplace.native_running")),
            Status::Stopping | Status::Stopped => ui.label(t!("marketplace.native_stopping")),
            Status::Failed(error) => {
                ui.label(transfer::native_error(error));
                return;
            }
            _ => return,
        };
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        if matches!(status, Status::Running { .. })
            && self
                .package
                .release
                .capabilities
                .iter()
                .any(|name| name == ui::CAPABILITY)
        {
            self.show_panel(ui, &status);
        }
    }

    fn show_panel(&mut self, ui: &mut Ui, status: &Status) {
        let client = self.lock().client();
        if let Some(panel) = &mut self.panel
            && ui.button(t!("marketplace.close_native_panel")).clicked()
        {
            panel.close(client);
            self.panel = None;
            self.rejected_action = false;
            return;
        }
        if self.panel.is_none() && ui.button(t!("marketplace.open_native_panel")).clicked() {
            let panel = PluginView::new(
                &self.package.release.id,
                panel_error,
                "marketplace.native_panel_loading",
            );
            self.panel = Some(panel.in_project(self.root.clone()));
        }
        let Some(panel) = &mut self.panel else { return };
        let action = panel.show_with(ui, &client, status, false, |form, ui, view, enabled| {
            if !view.outputs.is_empty()
                || view
                    .sections
                    .iter()
                    .flat_map(|section| &section.controls)
                    .any(|control| {
                        matches!(
                            control.kind,
                            ControlKind::Region { .. } | ControlKind::Tabs { .. }
                        )
                    })
            {
                ui.label(t!("marketplace.native_panel_unsupported"));
            }
            form.show(ui, view, enabled)
        });
        if action.is_some() {
            self.rejected_action = true;
        }
        if self.rejected_action {
            ui.label(t!("marketplace.native_action_unsupported"));
        }
    }
}

fn panel_error(error: &Error) -> String {
    match error {
        Error::Manifest(_) | Error::Missing | Error::Installation | Error::Incompatible => {
            transfer::native_error(error)
        }
        _ => t!("marketplace.error.native_panel").into_owned(),
    }
}
