//! The Debugowanie tab of the dock: the controls, the call stack, the variables and the
//! program's output.

use crate::button::ActionButton;
use crate::{
    App, Context, RichText, Ui,
    debugger::{Session, StackFrame, State, Variable},
    name, pal,
};

enum Click {
    Start,
    Command(&'static str),
    Stop,
    Frame(usize),
    Toggle(usize),
}

impl App {
    pub(super) fn debug_view(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut click = self.debug_toolbar(ui);
        if let Some(error) = &self.debugger.error {
            ui.add(
                egui::Label::new(
                    RichText::new(error)
                        .color(pal().amber)
                        .monospace()
                        .size(11.5),
                )
                .selectable(true)
                .wrap(),
            );
        }
        if let Some(session) = &self.debugger.session {
            ui.columns(3, |columns| {
                if let Some(clicked) = stack_column(&mut columns[0], session) {
                    click = Some(clicked);
                }
                if let Some(clicked) = variables_column(&mut columns[1], session) {
                    click = Some(clicked);
                }
                output_column(&mut columns[2], session);
            });
        } else if !self.debugger.building && self.debugger.error.is_none() {
            ui.label(RichText::new(t!("debug_panel.hint")).color(pal().muted));
        }
        let session = self.debugger.session.as_mut();
        match (click, session) {
            (Some(Click::Start), _) => self.start_debugging(ctx),
            (Some(Click::Command(command)), Some(session)) => session.command(command),
            (Some(Click::Stop), Some(session)) => session.stop(),
            (Some(Click::Frame(index)), Some(session)) => {
                session.select_frame(index);
                self.show_frame();
            }
            (Some(Click::Toggle(index)), Some(session)) => session.toggle(index),
            _ => {}
        }
    }

    fn debug_toolbar(&self, ui: &mut Ui) -> Option<Click> {
        let mut click = None;
        let state = self.debugger.session.as_ref().map(|session| &session.state);
        let stopped = matches!(state, Some(State::Stopped { .. }));
        let live = self.debugger.active();
        ui.horizontal(|ui| {
            let start = if stopped {
                t!("debug_panel.continue")
            } else {
                t!("debug_panel.debug")
            };
            if ui
                .add_enabled(!live || stopped, ActionButton::secondary(start).toolbar())
                .clicked()
            {
                click = Some(Click::Start);
            }
            for (command, label, key) in [
                ("next", t!("debug_panel.step_over"), "F10"),
                ("stepIn", t!("debug_panel.step_into"), "F11"),
                ("stepOut", t!("debug_panel.step_out"), "Shift+F11"),
            ] {
                if ui
                    .add_enabled(stopped, ActionButton::secondary(label).toolbar())
                    .on_hover_text(key)
                    .clicked()
                {
                    click = Some(Click::Command(command));
                }
            }
            if ui
                .add_enabled(
                    matches!(state, Some(State::Running)),
                    ActionButton::secondary(t!("debug_panel.pause")).toolbar(),
                )
                .clicked()
            {
                click = Some(Click::Command("pause"));
            }
            if ui
                .add_enabled(
                    live && !self.debugger.building,
                    ActionButton::secondary(t!("debug_panel.stop")).toolbar(),
                )
                .on_hover_text("Shift+F5")
                .clicked()
            {
                click = Some(Click::Stop);
            }
            let status = match (self.debugger.building, state) {
                (true, _) => t!("debug_panel.status.building").into_owned(),
                (_, Some(State::Starting)) => t!("debug_panel.status.starting").into_owned(),
                (_, Some(State::Running)) => t!("debug_panel.status.running").into_owned(),
                (_, Some(State::Stopped { reason, .. })) => {
                    t!("debug_panel.status.stopped", reason = reason).into_owned()
                }
                (_, Some(State::Ended(why))) => why.clone(),
                (_, None) => String::new(),
            };
            if self.debugger.building || matches!(state, Some(State::Starting | State::Running)) {
                ui.spinner();
            }
            ui.label(RichText::new(status).color(pal().muted));
        });
        ui.add_space(4.0);
        click
    }
}

/// A frame in the call stack: its function, then the file name and line when known.
fn frame_text(frame: &StackFrame) -> String {
    match &frame.path {
        Some(path) => format!("{} · {}:{}", frame.name, name(path), frame.line),
        None => frame.name.clone(),
    }
}

/// A row of the variables tree: an arrow for one with children, then the name, and the
/// value unless the row is a scope.
fn variable_text(variable: &Variable) -> String {
    let arrow = match (variable.reference != 0, variable.expanded) {
        (false, _) => "  ",
        (true, true) => "▾ ",
        (true, false) => "▸ ",
    };
    if variable.kind == "scope" {
        format!("{arrow}{}", variable.name)
    } else {
        format!("{arrow}{} = {}", variable.name, variable.value)
    }
}

fn stack_column(ui: &mut Ui, session: &Session) -> Option<Click> {
    let mut click = None;
    ui.label(
        RichText::new(t!("debug_panel.call_stack"))
            .size(11.0)
            .strong()
            .color(pal().muted),
    );
    egui::ScrollArea::vertical()
        .id_salt("debug-stack")
        .show(ui, |ui| {
            for (index, frame) in session.frames.iter().enumerate() {
                let text = RichText::new(frame_text(frame))
                    .monospace()
                    .size(12.0)
                    .color(if frame.path.is_some() {
                        pal().ink
                    } else {
                        pal().muted
                    });
                if ui.selectable_label(index == session.frame, text).clicked() {
                    click = Some(Click::Frame(index));
                }
            }
        });
    click
}

fn variables_column(ui: &mut Ui, session: &Session) -> Option<Click> {
    let mut click = None;
    ui.label(
        RichText::new(t!("debug_panel.variables"))
            .size(11.0)
            .strong()
            .color(pal().muted),
    );
    egui::ScrollArea::vertical()
        .id_salt("debug-variables")
        .show(ui, |ui| {
            for (index, variable) in session.variables.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(variable.depth as f32 * 14.0);
                    let text = if variable.kind == "scope" {
                        RichText::new(variable_text(variable)).strong().size(12.0)
                    } else {
                        RichText::new(variable_text(variable))
                            .monospace()
                            .size(12.0)
                    };
                    let response = ui.add(
                        egui::Label::new(text)
                            .truncate()
                            .sense(egui::Sense::click()),
                    );
                    let response = if variable.kind.is_empty() || variable.kind == "scope" {
                        response
                    } else {
                        response.on_hover_text(&variable.kind)
                    };
                    if response.clicked() {
                        click = Some(Click::Toggle(index));
                    }
                });
            }
        });
    click
}

fn output_column(ui: &mut Ui, session: &Session) {
    ui.label(
        RichText::new(t!("debug_panel.output", program = session.program))
            .size(11.0)
            .strong()
            .color(pal().muted),
    );
    egui::ScrollArea::vertical()
        .id_salt("debug-output")
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&session.output).monospace().size(11.5))
                    .selectable(true)
                    .wrap(),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn variable(kind: &str, reference: i64, expanded: bool) -> Variable {
        Variable {
            name: "count".into(),
            value: "3".into(),
            kind: kind.into(),
            reference,
            depth: 0,
            expanded,
        }
    }

    #[test]
    fn frames_show_the_file_name_and_line_when_known() {
        let mut frame = StackFrame {
            id: 1,
            name: "app::main".into(),
            path: Some(PathBuf::from("/work/project/src/main.rs")),
            line: 42,
        };
        assert_eq!(frame_text(&frame), "app::main · main.rs:42");
        frame.path = None;
        assert_eq!(frame_text(&frame), "app::main");
    }

    #[test]
    fn variables_show_an_arrow_only_when_they_have_children() {
        assert_eq!(variable_text(&variable("i32", 0, false)), "  count = 3");
        assert_eq!(variable_text(&variable("i32", 0, true)), "  count = 3");
        assert_eq!(variable_text(&variable("Vec", 7, false)), "▸ count = 3");
        assert_eq!(variable_text(&variable("Vec", 7, true)), "▾ count = 3");
    }

    #[test]
    fn scopes_show_no_value() {
        assert_eq!(variable_text(&variable("scope", 5, true)), "▾ count");
    }
}
