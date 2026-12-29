#![expect(
    clippy::disallowed_methods,
    reason = "plain widgets stand for what is around the component"
)]

use super::*;
use crate::theme;
use egui::Key;
use egui::accesskit::Toggled;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const OPTIONS: [&str; 4] = ["Inline", "Side by side", "Old only", "New only"];

/// The third option cannot be chosen.
fn harness(wide: Option<f32>) -> Harness<'static, usize> {
    let page = move |ui: &mut Ui, chosen: &mut usize| {
        theme::apply(ui.ctx(), "material");
        let options = OPTIONS.iter().enumerate();
        let options = options.map(|(index, text)| Choice::new(index, *text).enabled(index != 2));
        let mut choice = Segmented::new("Diff layout", options);
        if let Some(wide) = wide {
            choice = choice.wide(wide);
        }
        let width = choice.width(ui);
        let drawn = choice.draw(ui, chosen);
        assert_eq!(drawn.rect.size(), vec2(width, 32.0));
        let _ = ui.button("After");
    };
    let mut harness = Harness::new_ui_state(page, 0);
    harness.run_steps(3);
    harness
}

fn press(harness: &mut Harness<'_, usize>, key: Key) {
    harness.key_press(key);
    harness.run_steps(3);
}

#[test]
fn the_tree_has_a_group_of_radio_buttons() {
    let harness = harness(None);
    let group = harness.get_by_role_and_label(Kind::RadioGroup, "Diff layout");
    assert_eq!(group.accesskit_node().data().size_of_set(), Some(4));
    for (index, name) in OPTIONS.into_iter().enumerate() {
        let option = harness.get_by_role_and_label(Kind::RadioButton, name);
        let node = option.accesskit_node();
        let checked = Toggled::from(index == 0);
        assert_eq!(node.toggled(), Some(checked), "{name}");
        assert_eq!(node.data().position_in_set(), Some(index), "{name}");
        assert_eq!(node.is_disabled(), index == 2, "{name}");
        assert_eq!(option.rect().height(), 26.0);
    }
}

#[test]
fn it_is_one_stop_and_arrows_choose_what_is_enabled() {
    let mut harness = harness(None);
    press(&mut harness, Key::Tab);
    press(&mut harness, Key::ArrowRight);
    assert_eq!(*harness.state(), 1);
    press(&mut harness, Key::ArrowDown);
    assert_eq!(*harness.state(), 3);
    press(&mut harness, Key::ArrowRight);
    assert_eq!(*harness.state(), 0);
    press(&mut harness, Key::End);
    assert_eq!(*harness.state(), 3);
    press(&mut harness, Key::ArrowUp);
    assert_eq!(*harness.state(), 1);
    press(&mut harness, Key::Home);
    assert_eq!(*harness.state(), 0);
    press(&mut harness, Key::Tab);
    assert!(harness.get_by_label("After").accesskit_node().is_focused());
}

#[test]
fn a_click_chooses_and_a_disabled_option_stays_out() {
    let mut harness = harness(None);
    harness.get_by_label("Old only").click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 0);
    harness.get_by_label("New only").click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 3);
}

#[test]
fn the_options_of_a_wide_one_share_its_width() {
    let harness = harness(Some(300.0));
    let widths = OPTIONS.map(|name| harness.get_by_label(name).rect().width());
    assert!(
        widths.iter().all(|width| (*width - widths[0]).abs() < 0.1),
        "{widths:?}"
    );
}
