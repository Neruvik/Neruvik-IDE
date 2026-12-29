#![expect(
    clippy::disallowed_methods,
    reason = "plain widgets stand for what is around the component"
)]

use super::*;
use egui::os::OperatingSystem;
use egui_kittest::{Harness, kittest::Queryable as _};

struct Page {
    text: String,
    open: bool,
    tone: Tone,
    answer: Option<Answer>,
}

/// A page with a text field in which the person types, and a question over it.
fn harness(tone: Tone, os: OperatingSystem) -> Harness<'static, Page> {
    let page = Page {
        text: String::new(),
        open: false,
        tone,
        answer: None,
    };
    let mut harness = Harness::builder()
        .with_size(vec2(700.0, 400.0))
        .with_os(os)
        .build_ui_state(
            |ui, page: &mut Page| {
                give_keyboard_back(ui.ctx());
                // Drawn first, as the project tree's question is before the editor.
                if page.open {
                    let question = Confirm {
                        tone: page.tone,
                        ..Confirm::new("test-question", "Sure?", "Do it").alternative("Other")
                    };
                    let answer = question.cancel("Cancel").show(ui.ctx(), |ui| {
                        ui.label("Details");
                    });
                    if answer.is_some() {
                        page.answer = answer;
                        page.open = false;
                    }
                }
                let label = ui.label("Text").id;
                ui.add(egui::TextEdit::multiline(&mut page.text).id(Id::unique("field")))
                    .labelled_by(label);
            },
            page,
        );
    harness
        .ctx
        .memory_mut(|memory| memory.request_focus(Id::unique("field")));
    harness.run();
    harness.state_mut().open = true;
    harness.run();
    harness
}

#[test]
fn enter_confirms_only_what_destroys_nothing() {
    for (tone, expected) in [
        (Tone::Question, Answer::Confirm),
        (Tone::Caution, Answer::Cancel),
        (Tone::Danger, Answer::Cancel),
    ] {
        let mut harness = harness(tone, OperatingSystem::Nix);
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().answer, Some(expected));
    }
}

#[test]
fn escape_cancels_and_the_keyboard_goes_back() {
    for key in [egui::Key::Escape, egui::Key::Enter] {
        let mut harness = harness(Tone::Danger, OperatingSystem::Nix);
        harness.event(egui::Event::Text("lost".into()));
        harness.run();
        harness.key_press(key);
        harness.run();
        assert_eq!(harness.state().answer, Some(Answer::Cancel));
        harness.event(egui::Event::Text("kept".into()));
        harness.run();
        // Neither what was typed over the dialog nor the key that closed it is in the text.
        assert_eq!(harness.state().text, "kept");
    }
}

#[test]
fn the_focus_can_move_to_the_other_buttons() {
    let mut harness = harness(Tone::Danger, OperatingSystem::Nix);
    harness.key_press(egui::Key::Tab);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_ne!(harness.state().answer, Some(Answer::Cancel));
    assert!(harness.state().answer.is_some());
}

#[test]
fn buttons_are_in_the_order_of_the_platform() {
    for (os, expected) in [
        (OperatingSystem::Mac, ["Cancel", "Other", "Do it"]),
        (OperatingSystem::Nix, ["Cancel", "Other", "Do it"]),
        (OperatingSystem::Windows, ["Do it", "Other", "Cancel"]),
    ] {
        let harness = harness(Tone::Question, os);
        let mut labels = expected;
        labels.sort_by(|a, b| {
            let left = |label: &str| harness.get_by_label(label).rect().left();
            left(a).total_cmp(&left(b))
        });
        assert_eq!(labels, expected);
    }
}

/// A page with a text field, and over it a question for a name that is accepted when not empty.
fn naming() -> Harness<'static, (String, String, bool, Option<Answer>)> {
    let state = (String::new(), String::new(), false, None);
    let mut harness = Harness::builder()
        .with_size(vec2(700.0, 400.0))
        .build_ui_state(
            |ui, (text, name, open, answer): &mut (String, String, bool, Option<Answer>)| {
                give_keyboard_back(ui.ctx());
                let label = ui.label("Text").id;
                ui.add(egui::TextEdit::multiline(text).id(Id::unique("field")))
                    .labelled_by(label);
                if *open {
                    let ready = !name.is_empty();
                    let question = Confirm::new("test-name", "Name?", "Create").enabled(ready);
                    *answer = question.show_form(ui.ctx(), |ui, form| {
                        form.line(ui, TextField::new(name).hint("name"));
                    });
                    *open = answer.is_none();
                }
            },
            state,
        );
    harness
        .ctx
        .memory_mut(|memory| memory.request_focus(Id::unique("field")));
    harness.run();
    harness.state_mut().2 = true;
    harness.run();
    harness
}

#[test]
fn a_field_has_the_keyboard_and_enter_confirms_what_is_accepted() {
    let mut harness = naming();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(harness.state().3, None);
    harness.event(egui::Event::Text("topic".into()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(harness.state().3, Some(Answer::Confirm));
    assert_eq!(harness.state().1, "topic");
    harness.event(egui::Event::Text("back".into()));
    harness.run();
    assert_eq!(harness.state().0, "back");
}

#[test]
fn a_click_outside_keeps_what_is_typed() {
    let mut harness = naming();
    harness.event(egui::Event::Text("topic".into()));
    harness.run();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerMoved(egui::pos2(5.0, 390.0)));
        harness.event(egui::Event::PointerButton {
            pos: egui::pos2(5.0, 390.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.run();
    }
    assert!(harness.state().2);
    assert_eq!(harness.state().1, "topic");
    harness.key_press(Key::Escape);
    harness.run();
    assert_eq!(harness.state().3, Some(Answer::Cancel));
}

#[test]
fn a_screen_reader_hears_what_the_dialog_is() {
    use egui::accesskit::Role;
    for (tone, role) in [
        (Tone::Question, Role::Dialog),
        (Tone::Caution, Role::Dialog),
        (Tone::Danger, Role::AlertDialog),
    ] {
        let harness = harness(tone, OperatingSystem::Nix);
        let dialog = harness.get_by_role_and_label(role, "Sure?");
        // The buttons are in the dialog.
        let _ = dialog.get_by_role_and_label(Role::Button, "Do it");
    }
}

#[test]
fn a_question_beside_the_work_leaves_the_keyboard_alone() {
    let mut harness = Harness::builder()
        .with_size(vec2(700.0, 400.0))
        .build_ui_state(
            |ui, (text, answer): &mut (String, Option<Answer>)| {
                let label = ui.label("Text").id;
                ui.add(egui::TextEdit::multiline(text).id(Id::unique("field")))
                    .labelled_by(label);
                let question = Confirm::new("test-beside", "Allow it?", "Allow").beside();
                *answer = answer.or(question.show(ui.ctx(), |_| {}));
            },
            (String::new(), None),
        );
    harness
        .ctx
        .memory_mut(|memory| memory.request_focus(Id::unique("field")));
    harness.run();
    harness.event(egui::Event::Text("more".into()));
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(*harness.state(), ("more\n".to_owned(), None));
    let dialog = harness.get_by_role_and_label(egui::accesskit::Role::Dialog, "Allow it?");
    dialog.get_by_label("Allow").click();
    harness.run();
    assert_eq!(harness.state().1, Some(Answer::Confirm));
}
