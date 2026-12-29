use super::*;
use crate::theme;
use egui::accesskit::Role as Kind;
use egui::{Key, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

fn harness(card: Card) -> Harness<'static, u32> {
    let page = move |ui: &mut Ui, pressed: &mut u32| {
        theme::apply(ui.ctx(), "material");
        ui.add_space(8.0);
        let shown = card.press(ui, "neruvik", |ui| ui.label("~/projects/neruvik"));
        *pressed += u32::from(shown.response.clicked());
    };
    let mut harness = Harness::builder()
        .with_size(vec2(300.0, 120.0))
        .build_ui_state(page, 0);
    harness.run_steps(3);
    harness
}

fn surface(harness: &Harness<'_, u32>) -> egui::epaint::RectShape {
    let rect = harness.get_by_label("neruvik").rect();
    let shapes = harness.output().shapes.iter();
    let mut found = shapes.filter_map(|shape| match &shape.shape {
        Shape::Rect(shape) if shape.rect == rect => Some(shape.clone()),
        _ => None,
    });
    found.next().expect("the surface of the card")
}

#[test]
fn each_state_has_the_colors_of_the_design() {
    let p = pal();
    for (card, fill, line) in [
        (Card::new(), p.card, p.line),
        (Card::new().selected(true), p.active, p.accent),
        (Card::new().problem(true), p.card, p.error),
    ] {
        let harness = harness(card);
        let surface = surface(&harness);
        assert_eq!((surface.fill, surface.stroke.color), (fill, line));
        assert_eq!(surface.corner_radius, egui::CornerRadius::same(8));
    }
    let mut harness = harness(Card::new());
    harness.get_by_label("neruvik").hover();
    harness.run_steps(3);
    let surface = surface(&harness);
    assert_eq!(surface.fill, p.hover);
    assert_eq!(surface.stroke.color, p.accent_line);
}

#[test]
fn the_whole_card_is_pressed_with_the_pointer_and_the_keyboard() {
    let mut harness = harness(Card::new().selected(true));
    let card = harness.get_by_label("neruvik");
    let node = card.accesskit_node();
    assert_eq!(node.role(), Kind::Button);
    assert_eq!(node.toggled(), Some(egui::accesskit::Toggled::True));
    card.click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 1);
    harness.get_by_label("neruvik").focus();
    harness.run_steps(2);
    let accent = pal().accent;
    let ring = harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, Shape::Rect(rect)
            if rect.stroke.color == accent && rect.corner_radius == egui::CornerRadius::same(12))
    });
    assert!(ring, "a ring around the card");
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    assert_eq!(*harness.state(), 2);
}
