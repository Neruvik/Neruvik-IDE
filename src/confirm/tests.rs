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
