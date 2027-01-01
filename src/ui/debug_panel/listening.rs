//! The panel while it waits for Xdebug: what PHP needs to connect, or what came since.

use super::{Click, Mood, running};
use crate::button::IconButton;
use crate::empty_state::EmptyState;
use crate::theme::{control, text};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Ui, pal};
use egui::text::LayoutJob;
use egui::{
    Align, Color32, FontId, Frame, Label, Layout, Margin, Rect, RichText, Stroke, TextFormat, pos2,
    vec2,
};

/// The settings, as wide as in the design.
const BOX: f32 = 430.0;

impl App {
    pub(super) fn listening(&mut self, ui: &mut Ui, wide: bool, port: u16) -> Option<Click> {
        let click = self.breakpoint_list(ui, wide);
        let session = self.debugger.session.as_ref()?;
        if session.output.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("debug-listening")
                .auto_shrink([false, false])
                .show(ui, |ui| settings(ui, port));
        } else {
            running(ui, session, Mood::Runs);
        }
        click
    }
}

/// What `php.ini` needs.
fn lines(port: u16) -> [(&'static str, String); 4] {
    [
        ("xdebug.mode", "debug".into()),
        ("xdebug.start_with_request", "yes".into()),
        ("xdebug.client_host", "127.0.0.1".into()),
        ("xdebug.client_port", port.to_string()),
    ]
}

fn settings(ui: &mut Ui, port: u16) {
    EmptyState::new(MenuIcon::Bug, t!("debug_panel.listening", port = port))
        .about(t!("debug_panel.listening.about"))
        .inline()
        .wide()
        .show(ui);
    let lines = lines(port);
    // The panel is low, and the rest belongs to it.
    ui.add_space(-6.0);
    let width = BOX.min(ui.available_width() - 24.0);
    ui.with_layout(Layout::top_down(Align::Center), |ui| {
        let border = Stroke::new(1.0_f32, pal().line);
        let frame = Frame::new().fill(pal().side).stroke(border);
        let frame = frame
            .corner_radius(8)
            .inner_margin(Margin::symmetric(14, 9));
        let shown = frame.show(ui, |ui| {
            ui.set_width(width - 28.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (name, value) in &lines {
                    let format =
                        |ink: Color32| TextFormat::simple(FontId::monospace(text::SMALL), ink);
                    let mut job = LayoutJob::default();
                    job.append(name, 0.0, format(pal().blue));
                    job.append(&format!(" = {value}"), 0.0, format(pal().ink));
                    ui.add(Label::new(job).selectable(true).truncate());
                }
            });
        });
        let corner = shown.response.rect.right_top() + vec2(-control::ROW - 6.0, 6.0);
        let place = Rect::from_min_size(pos2(corner.x, corner.y), vec2(control::ROW, control::ROW));
        let copy = IconButton::new(MenuIcon::Copy, t!("debug_panel.listening.copy")).row();
        if copy
            .show_at(ui, ui.scope_id().with("copy"), place)
            .clicked()
        {
            let text = lines.map(|(name, value)| format!("{name} = {value}\n"));
            ui.copy_text(text.concat());
        }
        ui.add_space(6.0);
        let note = RichText::new(t!("debug_panel.listening.where"));
        ui.add(Label::new(note.size(text::SMALL).color(pal().muted)).wrap());
        ui.add_space(12.0);
    });
}
