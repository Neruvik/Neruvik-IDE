//! The dialog of a new secret. Its value goes to the keychain of the system, and a request uses it
//! as a variable.

use crate::button::{ActionButton, IconButton};
use crate::dialog::{PADDING, Surface, footer, from_right, heading};
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::text;
use crate::{App, pal};
use egui::{Align, Context, Layout, Margin, RichText, Stroke, Ui};

const WIDTH: f32 = 440.0;

/// What is typed in the dialog.
#[derive(Default)]
pub(super) struct Form {
    /// The environment that gets the secret; without one, it is there for all of them.
    environment: Option<String>,
    name: String,
    value: String,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ends {
    Close,
    Save,
}

impl Form {
    pub(super) fn new(environment: Option<&str>) -> Self {
        Self {
            environment: environment.map(str::to_owned),
            ..Self::default()
        }
    }

    fn fields(&mut self, ui: &mut Ui, dialog: &mut crate::dialog::Form) {
        let name = t!("http.secret.name");
        ui.label(RichText::new(name.clone()).size(text::SMALL));
        ui.add_space(4.0);
        let field = TextField::new(&mut self.name).name(name).hint("api_key");
        dialog.first(&ui.add(field.id(egui::Id::unique("http-secret-name"))));
        ui.add_space(12.0);
        let value = t!("http.secret.value");
        ui.label(RichText::new(value.clone()).size(text::SMALL));
        ui.add_space(4.0);
        ui.add(TextField::new(&mut self.value).name(value).secret(true));
        ui.add_space(8.0);
        let help = RichText::new(t!("http.secret.help")).size(text::SMALL);
        ui.add(egui::Label::new(help.color(pal().muted)).wrap());
        if let Some(error) = &self.error {
            ui.add_space(12.0);
            Message::error(error).show(ui);
        }
    }

    /// How a request refers to the secret at the left, and the buttons.
    fn foot(&self, ui: &mut Ui) -> Option<Ends> {
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter()
            .hline(ui.max_rect().x_range(), ui.cursor().top(), line);
        let mut ends = None;
        footer(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for button in from_right(ui.ctx(), [Ends::Save, Ends::Close]) {
                    let drawn = match button {
                        Ends::Save => ActionButton::primary(t!("common.save")),
                        Ends::Close => ActionButton::secondary(t!("common.cancel")),
                    };
                    if ui.add(drawn).clicked() {
                        ends = Some(button);
                    }
                }
                let name = self.name.trim();
                if !name.is_empty() {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let used = RichText::new(format!("{{{{{name}}}}}"));
                        let used = used.monospace().size(text::SMALL).color(pal().amber);
                        ui.add(egui::Label::new(used).truncate());
                    });
                }
            });
        });
        ends
    }
}

impl App {
    /// The dialog of a new secret, while it is open.
    pub(super) fn secret_dialog(&mut self, ctx: &Context) {
        let Some(mut form) = self.http.secret_form.take() else {
            return;
        };
        let title = t!("http.secret.new");
        let surface = Surface::new("http-secret", WIDTH)
            .name(title.clone())
            .flush()
            .sticky();
        let ends = surface.show(ctx, Ends::Close, |ui, dialog| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut close = false;
            let margin = Margin::same(PADDING);
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                ui.horizontal(|ui| {
                    heading(ui, &title);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.add(IconButton::close(t!("common.close"))).clicked();
                    });
                });
                ui.add_space(12.0);
                form.fields(ui, dialog);
            });
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            let save = (enter && !form.value.is_empty()).then_some(Ends::Save);
            form.foot(ui).or(close.then_some(Ends::Close)).or(save)
        });
        match ends {
            Some(Ends::Close) => return,
            Some(Ends::Save) => {
                let name = form.name.trim().to_owned();
                let environment = form.environment.as_deref();
                match self.save_http_secret(environment, &name, &form.value) {
                    Ok(()) => {
                        self.status = t!("http.secret.saved", name = name).into_owned();
                        return;
                    }
                    Err(error) => form.error = Some(error),
                }
            }
            None => {}
        }
        self.http.secret_form = Some(form);
    }
}
