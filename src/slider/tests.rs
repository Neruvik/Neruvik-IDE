use super::*;
use crate::theme;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

fn harness() -> Harness<'static, f32> {
    let page = |ui: &mut Ui, value: &mut f32| {
        theme::apply(ui.ctx(), "material");
        slider(ui, "Font size", value, 12.0..=18.0);
    };
    let mut harness = Harness::new_ui_state(page, 14.0);
    harness.run_steps(3);
    harness
}

#[test]
fn the_keyboard_moves_it_and_it_stays_in_the_range() {
    let mut harness = harness();
    harness.get_by_label("Font size").focus();
    harness.run_steps(2);
    for (key, value) in [
        (Key::ArrowRight, 15.0),
        (Key::ArrowUp, 16.0),
        (Key::ArrowLeft, 15.0),
        (Key::End, 18.0),
        (Key::ArrowRight, 18.0),
        (Key::Home, 12.0),
        (Key::ArrowDown, 12.0),
    ] {
        harness.key_press(key);
        harness.run_steps(2);
        assert!((*harness.state() - value).abs() < f32::EPSILON, "{key:?}");
        assert!(harness.get_by_label("Font size").is_focused(), "{key:?}");
    }
}

#[test]
fn a_click_moves_it_there_and_a_screen_reader_hears_the_range() {
    let mut harness = harness();
    harness.get_by_label("Font size").click();
    harness.run_steps(3);
    assert!((*harness.state() - 15.0).abs() < f32::EPSILON, "the middle");
    let node = harness.get_by_label("Font size").accesskit_node();
    assert_eq!(node.numeric_value(), Some(15.0));
    assert_eq!(node.min_numeric_value(), Some(12.0));
    assert_eq!(node.max_numeric_value(), Some(18.0));
}
