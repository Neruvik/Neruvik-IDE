use super::*;
use crate::theme;
use egui::accesskit::Role as Kind;
use egui::{Key, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const REMOVE: &str = "Remove src/lib.rs from the context";

fn harness(text: &'static str, width: f32) -> Harness<'static, u32> {
    let page = move |ui: &mut Ui, removed: &mut u32| {
        theme::apply(ui.ctx(), "material");
        if Chip::new(text, REMOVE).hint("Remove from context").show(ui) {
            *removed += 1;
        }
    };
    let mut harness = Harness::builder()
        .with_size(vec2(width, 80.0))
        .build_ui_state(page, 0);
    harness.run_steps(3);
    harness
}

#[test]
fn only_the_cross_removes_it_with_the_pointer_and_the_keyboard() {
    let mut harness = harness("src/lib.rs", 300.0);
    let chip = harness.get_by_label("src/lib.rs");
    assert_eq!(chip.accesskit_node().role(), Kind::Label);
    let chip = chip.rect();
    assert!((chip.height() - 24.0).abs() < 0.1, "{chip:?}");
    let button = harness.get_by_label(REMOVE);
    assert_eq!(button.accesskit_node().role(), Kind::Button);
    assert!((button.rect().right() - chip.right()).abs() < 0.1);
    button.click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 1);

    harness.key_press(Key::Tab);
    harness.run_steps(2);
    assert!(harness.get_by_label(REMOVE).is_focused());
    let ring = Vec2::splat(20.0);
    let accent = pal().accent;
    let shown = harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, Shape::Rect(rect)
            if rect.stroke.color == accent && (rect.rect.size() - ring).length() < 0.1)
    });
    assert!(shown, "a ring around the cross and not around the chip");
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    assert_eq!(*harness.state(), 2);
}

#[test]
fn a_long_text_is_cut_and_the_cross_stays() {
    let long = "src/a/very/long/path/that/does/not/fit/in/the/panel/of/the/agent.rs";
    let harness = harness(long, 180.0);
    let chip = harness.get_by_label(long).rect();
    let button = harness.get_by_label(REMOVE).rect();
    assert!(chip.right() <= 180.0, "{chip:?}");
    assert!(chip.contains_rect(button), "{chip:?} {button:?}");
}
