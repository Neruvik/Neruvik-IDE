use super::*;
use crate::theme;
use egui::Shape;
use egui::accesskit::Role as Kind;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

fn harness(badge: impl Fn() -> Badge + 'static) -> Harness<'static> {
    let page = move |ui: &mut Ui| {
        theme::apply(ui.ctx(), "material");
        ui.add(badge());
    };
    let mut harness = Harness::builder()
        .with_size(vec2(400.0, 60.0))
        .build_ui(page);
    harness.run_steps(3);
    harness
}

fn pill(harness: &Harness<'_>, rect: Rect) -> egui::epaint::RectShape {
    let shapes = harness.output().shapes.iter();
    let mut found = shapes.filter_map(|shape| match &shape.shape {
        Shape::Rect(shape) if shape.rect == rect => Some(shape.clone()),
        _ => None,
    });
    found.next_back().expect("the pill")
}

#[test]
fn a_badge_is_a_pill_with_the_colors_of_its_tone() {
    let p = pal();
    for (tone, fill, line) in [
        (Tone::Neutral, p.soft_line, None),
        (Tone::Accent, p.active, None),
        (Tone::Success, p.card, Some(p.green)),
        (Tone::Warning, p.card, Some(p.amber)),
        (Tone::Error, p.error, None),
    ] {
        let harness = harness(move || Badge::new("2 warnings", tone));
        let node = harness.get_by_label("2 warnings");
        assert_eq!(node.accesskit_node().role(), Kind::Label);
        let rect = node.rect();
        assert!((rect.height() - 18.0).abs() < 0.1, "{tone:?} {rect:?}");
        let pill = pill(&harness, rect);
        assert_eq!(pill.fill, fill, "{tone:?}");
        assert_eq!(pill.corner_radius, egui::CornerRadius::same(9));
        let drawn = (pill.stroke.width > 0.0).then_some(pill.stroke.color);
        assert_eq!(drawn, line, "{tone:?}");
    }
}

#[test]
fn one_digit_beside_a_title_is_a_circle_and_a_long_name_is_cut() {
    let one = harness(|| Badge::count("3", false));
    let rect = one.get_by_label("3").rect();
    assert!((rect.width() - rect.height()).abs() < 0.1, "{rect:?}");

    let name = "a-very-long-name-of-a-file-that-does-not-fit.tar.gz";
    let cut = harness(move || Badge::new(name, Tone::Neutral).widest(120.0));
    // A screen reader still says it whole.
    let rect = cut.get_by_label(name).rect();
    assert!(rect.width() <= 120.1 && rect.width() > 90.0, "{rect:?}");
}
