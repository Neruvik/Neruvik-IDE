//! What goes into the agent besides the typed prompt: pictures, and the messages
//! queued while it works.

use crate::button::ActionButton;
use crate::chip::Chip;
use crate::theme::text;
use crate::{App, RichText, images::Image, pal};
use egui::Ui;
use std::path::Path;

impl App {
    /// The picture on the clipboard, attached to the next message.
    pub(crate) fn paste_image(&mut self) {
        match Image::from_clipboard() {
            Ok(Some(image)) => self.attach_image(image),
            Ok(None) => self.status = t!("agent_inputs.no_image").into_owned(),
            Err(error) => {
                self.status = t!("agent_inputs.clipboard_error", error = error).into_owned();
            }
        }
    }

    /// Ctrl+V in the composer: text pastes by itself, so a clipboard without a
    /// picture is not worth a message.
    pub(crate) fn paste_key_image(&mut self) {
        match Image::from_clipboard() {
            Ok(Some(image)) => self.attach_image(image),
            Ok(None) => {}
            Err(error) => {
                self.status = t!("agent_inputs.clipboard_error", error = error).into_owned();
            }
        }
    }

    /// Picture files chosen in a dialog.
    pub(crate) fn pick_images(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter(
                t!("agent_inputs.images_filter"),
                &["png", "jpg", "jpeg", "gif", "webp"],
            )
            .pick_files()
        else {
            return;
        };
        for path in paths {
            self.attach_image_file(&path);
        }
    }

    pub(crate) fn attach_image_file(&mut self, path: &Path) {
        match Image::from_file(path) {
            Ok(image) => self.attach_image(image),
            Err(error) => self.status = format!("{}: {error}", crate::name(path)),
        }
    }

    fn attach_image(&mut self, image: Image) {
        self.agent_images.push(image);
        self.panels.show(crate::tool_windows::Panel::Agent);
        self.agent_activity = false;
        self.status.clear();
    }

    /// The attached pictures as chips, each removable.
    pub(crate) fn composer_images(&mut self, ui: &mut Ui) {
        if self.agent_images.is_empty() {
            return;
        }
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            for (index, image) in self.agent_images.iter().enumerate() {
                let name = t!("agent_inputs.remove_image.name", name = image.name);
                let chip = Chip::new(format!("🖼 {}", image.name), name);
                if chip.hint(t!("agent_inputs.remove_image")).show(ui) {
                    remove = Some(index);
                }
            }
        });
        if let Some(index) = remove {
            self.agent_images.remove(index);
        }
    }

    /// Messages waiting for the agent, oldest first, each removable; after a stop the
    /// queue waits until it is resumed.
    pub(crate) fn composer_queue(&mut self, ui: &mut Ui) {
        if self.agent_queue.is_empty() {
            return;
        }
        let mut remove = None;
        let mut resume = false;
        ui.horizontal(|ui| {
            let title = if self.queue_paused {
                t!("agent_inputs.queue_paused")
            } else {
                t!("agent_inputs.queue")
            };
            ui.label(RichText::new(title).size(text::SMALL).color(pal().muted));
            if self.queue_paused {
                resume = ui
                    .add(ActionButton::secondary(t!("agent_inputs.resume")).row())
                    .clicked();
            }
        });
        for (index, item) in self.agent_queue.iter().enumerate() {
            let mut text: String = item
                .prompt
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(70)
                .collect();
            if !item.images.is_empty() {
                text.push_str(&format!(" · 🖼 {}", item.images.len()));
            }
            let text = format!("{}. {text}", index + 1);
            let name = t!("agent_inputs.remove_queued.name", text = text).into_owned();
            let chip = Chip::new(text, name).hint(t!("agent_inputs.remove_queued"));
            if chip.show(ui) {
                remove = Some(index);
            }
        }
        if let Some(index) = remove {
            self.agent_queue.remove(index);
        }
        if resume {
            self.queue_paused = false;
        }
    }
}
