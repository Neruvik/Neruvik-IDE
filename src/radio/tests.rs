use super::*;
use crate::theme;
use egui::Key;
use egui::accesskit::Toggled;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

fn harness() -> Harness<'static, u8> {
    let page = |ui: &mut Ui, value: &mut u8| {
        theme::apply(ui.ctx(), "material");
        ui.set_max_width(260.0);
        Radio::new("When a task is done")
            .option(
                0,
                "Merge",
                "The work is merged as soon as the checks pass, whoever wrote it.",
            )
            .option(1, "Open a pull request", "You review it.")
            .option(2, "Keep", "Nothing leaves the worktree.")
            .show(ui, value);
    };
    let mut harness = Harness::new_ui_state(page, 0);
    harness.run_steps(3);
    harness
}

#[test]
fn a_click_on_what_explains_an_option_chooses_it() {
    let mut harness = harness();
    let rect = harness.get_by_label("Open a pull request").rect();
    harness.hover_at(rect.right_bottom() - vec2(4.0, 4.0));
    harness.drag_at(rect.right_bottom() - vec2(4.0, 4.0));
    harness.drop_at(rect.right_bottom() - vec2(4.0, 4.0));
    harness.run_steps(3);
    assert_eq!(*harness.state(), 1);
}

#[test]
fn it_is_one_stop_and_the_arrows_choose() {
    let mut harness = harness();
    harness.key_press(Key::Tab);
    harness.run_steps(2);
    assert!(harness.get_by_label("Merge").is_focused());
    harness.key_press(Key::ArrowDown);
    harness.run_steps(3);
    assert_eq!(*harness.state(), 1);
    assert!(harness.get_by_label("Open a pull request").is_focused());
    harness.key_press(Key::ArrowUp);
    harness.run_steps(3);
    harness.key_press(Key::ArrowUp);
    harness.run_steps(3);
    assert_eq!(*harness.state(), 2, "from the first to the last");
}

#[test]
fn a_screen_reader_hears_the_place_and_the_text_below() {
    let harness = harness();
    let node = |name| harness.get_by_label(name).accesskit_node();
    assert_eq!(node("Merge").toggled(), Some(Toggled::True));
    assert_eq!(node("Keep").toggled(), Some(Toggled::False));
    assert_eq!(node("Keep").data().position_in_set(), Some(2));
    assert_eq!(
        node("Keep").data().description(),
        Some("Nothing leaves the worktree.")
    );
    let group = harness.get_by_role(Kind::RadioGroup).accesskit_node();
    assert_eq!(group.label().as_deref(), Some("When a task is done"));
    // The long text goes on below, and the options do not lie on each other.
    let rect = |name| harness.get_by_label(name).rect();
    assert!(rect("Merge").width() <= 261.0);
    assert!(rect("Merge").height() > rect("Keep").height());
    assert!(rect("Open a pull request").top() >= rect("Merge").bottom());
}
