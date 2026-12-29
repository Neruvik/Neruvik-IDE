use super::*;
use crate::theme;
use egui::accesskit::{Role as Kind, Toggled};
use egui::{Key, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const NAME: &str = "dialog.rs";

fn harness(row: ListRow) -> Harness<'static, u32> {
    let page = move |ui: &mut Ui, pressed: &mut u32| {
        theme::apply(ui.ctx(), "material");
        *pressed += u32::from(row.show(ui, NAME).1.clicked());
    };
    let mut harness = Harness::builder()
        .with_size(vec2(268.0, 100.0))
        .build_ui_state(page, 0);
    harness.run_steps(3);
    harness
}

fn fill(harness: &Harness<'_, u32>) -> Option<Color32> {
    let rect = harness.get_by_label(NAME).rect();
    harness
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Rect(shape)
                if shape.rect == rect && shape.corner_radius == egui::CornerRadius::same(6) =>
            {
                Some(shape.fill)
            }
            _ => None,
        })
}

#[test]
fn each_state_has_the_fill_of_the_design() {
    let p = pal();
    let row = ListRow::new();
    for (row, expected) in [
        (row, None),
        (row.selected(false), None),
        (row.selected(true), Some(p.active)),
        (row.marked(true), Some(p.soft_line)),
        (row.selected(true).marked(true), Some(p.active)),
    ] {
        assert_eq!(fill(&harness(row)), expected);
    }
    assert_eq!(row.selected(true).ink(), p.active_ink);
    assert_eq!(row.marked(true).ink(), p.ink);
    let mut harness = harness(row);
    harness.get_by_label(NAME).hover();
    harness.run_steps(3);
    assert_eq!(fill(&harness), Some(p.hover));
}

#[test]
fn it_has_the_height_the_name_and_the_state_of_its_kind() {
    for height in [row::DENSE, row::NORMAL, row::TALL] {
        let harness = harness(ListRow::new().height(height).selected(true));
        let row = harness.get_by_label(NAME);
        assert!((row.rect().height() - height).abs() < 0.1);
        let node = row.accesskit_node();
        assert_eq!(node.role(), Kind::Button);
        assert_eq!(node.toggled(), Some(Toggled::True));
    }
    let harness = harness(ListRow::new().expanded(false));
    let node = harness.get_by_label(NAME);
    assert_eq!(node.accesskit_node().data().is_expanded(), Some(false));
    assert_eq!(node.accesskit_node().toggled(), None);
}

#[test]
fn the_keyboard_reaches_it_and_shows_a_ring_inside() {
    let mut harness = harness(ListRow::new());
    harness.key_press(Key::Tab);
    harness.run_steps(2);
    let row = harness.get_by_label(NAME);
    assert!(row.is_focused());
    let inside = row.rect().shrink(1.0);
    let accent = pal().accent;
    let ring = harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, Shape::Rect(rect)
            if rect.stroke.color == accent && rect.rect == inside)
    });
    assert!(ring, "a ring inside the row");
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    assert_eq!(*harness.state(), 1);
}

#[test]
fn a_row_of_a_tree_with_its_own_keys_is_no_stop_of_tab() {
    let mut harness = harness(ListRow::new().sense(Sense::CLICK));
    harness.key_press(Key::Tab);
    harness.run_steps(2);
    assert!(!harness.get_by_label(NAME).is_focused());
}
