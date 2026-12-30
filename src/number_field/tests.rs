use super::*;
use crate::theme;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const NAME: &str = "Font size";

fn harness(start: u32) -> Harness<'static, u32> {
    let page = |ui: &mut Ui, value: &mut u32| {
        theme::apply(ui.ctx(), "material");
        let field = NumberField::new(NAME, 8..=32, 1).unit("px");
        field.show(ui, value);
        ui.label(format!("is {value}"));
    };
    let mut harness = Harness::new_ui_state(page, start);
    harness.run_steps(3);
    harness
}

fn press(harness: &mut Harness<'_, u32>, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(3);
}

/// Puts `text` in the place of what the field has.
fn write(harness: &mut Harness<'_, u32>, text: &str) {
    harness.get_by_label(NAME).focus();
    harness.run_steps(2);
    press(harness, Modifiers::COMMAND, Key::A);
    harness.get_by_label(NAME).type_text(text);
    harness.run_steps(2);
}

#[test]
fn a_number_counts_at_enter_and_not_while_it_is_typed() {
    let mut harness = harness(14);
    write(&mut harness, "20");
    assert_eq!(*harness.state(), 14);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(*harness.state(), 20);
    write(&mut harness, " 21 px ");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(*harness.state(), 21);
}

#[test]
fn a_number_outside_the_range_is_refused_and_not_changed() {
    let mut harness = harness(14);
    for text in ["900", "7", "-", "many"] {
        write(&mut harness, text);
        assert!(harness.query_by_label("From 8 to 32.").is_none());
        press(&mut harness, Modifiers::NONE, Key::Enter);
        assert_eq!(*harness.state(), 14, "{text}");
        assert!(harness.query_by_label("From 8 to 32.").is_some(), "{text}");
        let field = harness.get_by_label(NAME);
        assert_eq!(field.accesskit_node().value().as_deref(), Some(text));
    }
    write(&mut harness, "8");
    assert!(harness.query_by_label("From 8 to 32.").is_none());
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(*harness.state(), 8);
}

#[test]
fn escape_puts_the_old_number_back() {
    let mut harness = harness(14);
    write(&mut harness, "20");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(*harness.state(), 14);
    let field = harness.get_by_label(NAME);
    assert_eq!(field.accesskit_node().value().as_deref(), Some("14"));
}

#[test]
fn arrows_and_buttons_take_steps_and_stay_in_the_range() {
    let mut harness = harness(14);
    harness.get_by_label(NAME).focus();
    harness.run_steps(2);
    press(&mut harness, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(*harness.state(), 15);
    press(&mut harness, Modifiers::SHIFT, Key::ArrowUp);
    assert_eq!(*harness.state(), 25);
    press(&mut harness, Modifiers::SHIFT, Key::ArrowUp);
    assert_eq!(*harness.state(), 32);
    for _ in 0..4 {
        press(&mut harness, Modifiers::SHIFT, Key::ArrowDown);
    }
    assert_eq!(*harness.state(), 8);
    assert!(harness.get_by_label(NAME).is_focused());
    harness.get_by_label("Font size: one more").click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 9);
    harness.get_by_label("Font size: one less").click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 8);
}

#[test]
fn a_number_that_changes_elsewhere_takes_the_place_of_the_text() {
    let mut harness = harness(14);
    write(&mut harness, "900");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    *harness.state_mut() = 16;
    harness.run_steps(3);
    let field = harness.get_by_label(NAME);
    assert_eq!(field.accesskit_node().value().as_deref(), Some("16"));
    assert!(harness.query_by_label("From 8 to 32.").is_none());
}

#[test]
fn a_step_of_a_number_without_a_sign_ends_at_zero() {
    let field = NumberField::new("Size", 0_u32..=u32::MAX, 5);
    assert_eq!(field.stepped(3, false), 0);
    assert_eq!(field.stepped(0, false), 0);
    assert_eq!(field.stepped(u32::MAX - 2, true), u32::MAX);
    let money = NumberField::new("Budget", 0.0..=1000.0, 1.0).decimals(2);
    assert_eq!(money.read("2,50"), Some(2.5));
    assert_eq!(money.written(2.5), "2.50");
    assert_eq!(money.read("NaN"), None);
}
