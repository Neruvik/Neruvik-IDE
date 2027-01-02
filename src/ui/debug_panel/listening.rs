//! The panel while it waits for programs: what they need to connect, or what came since.

use super::{Click, Mood, running};
use crate::button::{ActionButton, IconButton};
use crate::debugger::Session;
use crate::empty_state::EmptyState;
use crate::message::Message;
use crate::theme::{control, text};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Ui, pal};
use egui::text::LayoutJob;
use egui::{
    Align, Color32, FontId, Frame, Label, Layout, Margin, Rect, RichText, Stroke, TextFormat, pos2,
    vec2,
};

use neruvik_plugin_api::debuggers::{KEY, Listens, PORT};

/// The settings, as wide as in the design.
const BOX: f32 = 430.0;

impl App {
    pub(super) fn listening(&mut self, ui: &mut Ui, wide: bool, port: u16) -> Option<Click> {
        let mut click = self.breakpoint_list(ui, wide);
        let session = self.debugger.session.as_ref()?;
        if let Some(path) = session.stranger() {
            click = stranger(ui, path).or(click);
        }
        if session.output.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("debug-listening")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(listens) = &session.about.listens {
                        let filled = |text: &str| filled(text, port, &session.key);
                        let name = session.about.setup.as_ref();
                        let name = name.map(|_| &*session.about.name);
                        if settings(ui, listens, name, &filled) {
                            click = Some(Click::Page);
                        }
                    }
                });
        } else {
            running(ui, session, Mood::Runs);
        }
        click
    }
}

/// What the panel says while nobody has connected.
pub(super) fn waits(session: &Session, port: u16) -> String {
    let listens = session.about.listens.as_ref();
    listens.map_or_else(String::new, |it| filled(&it.waiting, port, &session.key))
}

fn filled(text: &str, port: u16, key: &str) -> String {
    text.replace(PORT, &port.to_string()).replace(KEY, key)
}

/// A program has connected that is of no open project.
pub(super) fn stranger(ui: &mut Ui, path: &str) -> Option<Click> {
    let frame = Frame::new().inner_margin(Margin::symmetric(12, 8));
    let pressed = frame.show(ui, |ui| {
        let message = Message::warning(path).title(t!("debug_panel.stranger"));
        let hide = ActionButton::quiet(t!("debug_panel.stranger.hide"));
        let mine = ActionButton::secondary(t!("debug_panel.stranger.mine"));
        let (click, _) = message.show_with(ui, |ui| {
            ui.horizontal(|ui| {
                let mine = ui.add(mine.toolbar()).clicked();
                let hide = ui.add(hide.toolbar()).clicked();
                mine.then_some(Click::Targets)
                    .or(hide.then_some(Click::HideStranger))
            })
            .inner
        });
        click
    });
    pressed.inner
}

/// The port, and the windows that share it.
pub(super) fn port_of(port: u16, windows: &[String]) -> String {
    if windows.len() < 2 {
        return t!("debug_panel.listening.port", port = port).into_owned();
    }
    t!(
        "debug_panel.sharing",
        port = port,
        names = windows.join(", ")
    )
    .into_owned()
}

/// What a program needs. True when the person wants the settings of the debugger with this name.
fn settings(
    ui: &mut Ui,
    listens: &Listens,
    name: Option<&str>,
    filled: &impl Fn(&str) -> String,
) -> bool {
    let mut opens = false;
    EmptyState::new(MenuIcon::Bug, filled(&listens.waiting))
        .about(filled(&listens.about))
        .inline()
        .wide()
        .show(ui);
    if let Some(name) = name {
        ui.vertical_centered(|ui| {
            let label = t!("debug_panel.listening.setup", name = name);
            opens = ui.add(ActionButton::secondary(label).toolbar()).clicked();
        });
        ui.add_space(10.0);
    }
    if listens.settings.is_empty() {
        return opens;
    }
    let lines = listens.settings.iter();
    let lines: Vec<(&str, String)> = lines
        .map(|line| (&*line.name, filled(&line.value)))
        .collect();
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
            let text = lines.iter();
            let text = text.map(|(name, value)| format!("{name} = {value}\n"));
            ui.copy_text(text.collect());
        }
        ui.add_space(6.0);
        let note = RichText::new(filled(&listens.note));
        ui.add(Label::new(note.size(text::SMALL).color(pal().muted)).wrap());
        ui.add_space(12.0);
    });
    opens
}
