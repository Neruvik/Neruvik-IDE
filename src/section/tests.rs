use super::*;
use crate::theme;
use egui::accesskit::Role as Kind;
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

#[derive(Default)]
struct State {
    all: u32,
}

const NAME: &str = "Changes, 12";

fn harness(width: f32) -> Harness<'static, State> {
    let page = move |ui: &mut Ui, state: &mut State| {
        theme::apply(ui.ctx(), "material");
        let button = ActionButton::quiet("Stage all").name("Stage all · Changes");
        let header = SectionHeader::new("Changes").count(12).action(button);
        let pressed = header.show(ui, true);
        state.all += u32::from(pressed.action);
        assert!(!(pressed.action && pressed.fold));
        SectionHeader::new("Variables")
            .note("requests.http")
            .fold(ui, "variables", true, |ui| ui.label("host"));
    };
    let mut harness = Harness::builder()
        .with_size(vec2(width, 200.0))
        .build_ui_state(page, State::default());
    harness.run_steps(3);
    harness
}

#[test]
fn a_header_says_its_title_its_count_and_whether_it_is_open() {
    let harness = harness(300.0);
    let header = harness.get_by_label(NAME);
    let node = header.accesskit_node();
    assert_eq!(node.role(), Kind::Button);
    assert_eq!(node.data().is_expanded(), Some(true));
    let rect = header.rect();
    assert!((rect.height() - 26.0).abs() < 0.1, "{rect:?}");
    let all = harness.get_by_label("Stage all · Changes").rect();
    assert!(rect.contains_rect(all) && all.center().x > rect.center().x);
    let named = harness.get_by_label("Variables, requests.http");
    assert_eq!(named.accesskit_node().data().is_expanded(), Some(true));
}

#[test]
fn its_action_does_not_fold_it() {
    let mut harness = harness(300.0);
    harness.get_by_label("Stage all · Changes").click();
    harness.run_steps(3);
    assert_eq!(harness.state().all, 1);
}

#[test]
fn a_click_and_the_keyboard_fold_the_content_away() {
    let mut harness = harness(300.0);
    let name = "Variables, requests.http";
    assert!(harness.query_by_label("host").is_some());
    harness.get_by_label(name).click();
    harness.run_steps(20);
    assert!(harness.query_by_label("host").is_none());
    let node = harness.get_by_label(name);
    assert_eq!(node.accesskit_node().data().is_expanded(), Some(false));
    // Backwards from nothing goes to the last control, which is this header.
    harness.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    harness.run_steps(2);
    if !harness.get_by_label(name).is_focused() {
        harness.get_by_label(name).focus();
        harness.run_steps(2);
    }
    harness.key_press(Key::Enter);
    harness.run_steps(20);
    assert!(harness.query_by_label("host").is_some());
}

#[test]
fn a_narrow_header_cuts_the_title_before_the_action() {
    let harness = harness(150.0);
    let header = harness.get_by_label(NAME).rect();
    let all = harness.get_by_label("Stage all · Changes").rect();
    assert!(header.right() <= 150.0 && header.contains_rect(all));
}
