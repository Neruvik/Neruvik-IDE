use super::*;
use crate::theme;
use egui::accesskit::{Role as Kind, Toggled};
use egui::{Color32, Key, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

#[derive(Default)]
struct State {
    backup: bool,
    row: bool,
    icons: bool,
}

const BACKUP: &str = "Create a backup branch";

fn harness(width: f32) -> Harness<'static, State> {
    let page = |ui: &mut Ui, state: &mut State| {
        theme::apply(ui.ctx(), "material");
        if ui
            .ctx()
            .data(|data| data.get_temp(Id::unique("off")) == Some(true))
        {
            ui.disable();
        }
        ui.spacing_mut().interact_size.y = 16.0;
        ui.add(Checkbox::new(&mut state.backup, BACKUP));
        ui.add(Checkbox::without_text(&mut state.row, "src/lib.rs"));
        ui.add_space(10.0);
        switch(ui, &mut state.icons, "Icons only");
    };
    let mut harness = Harness::builder()
        .with_size(vec2(width, 160.0))
        .build_ui_state(page, State::default());
    harness.run_steps(3);
    harness
}

fn rects(
    harness: &Harness<'_, State>,
    fits: impl Fn(&egui::epaint::RectShape) -> bool,
) -> Vec<Rect> {
    let shapes = harness.output().shapes.iter();
    let rects = shapes.filter_map(|shape| match &shape.shape {
        Shape::Rect(rect) if fits(rect) => Some(rect.rect),
        _ => None,
    });
    rects.collect()
}

fn knob(harness: &Harness<'_, State>, fill: Color32) -> Option<Pos2> {
    harness
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Circle(circle) if circle.fill == fill => Some(circle.center),
            _ => None,
        })
}

#[test]
fn both_have_their_role_and_state_and_the_keyboard_changes_them() {
    let mut harness = harness(300.0);
    for (role, name) in [
        (Kind::CheckBox, BACKUP),
        (Kind::CheckBox, "src/lib.rs"),
        (Kind::Switch, "Icons only"),
    ] {
        let toggled = |harness: &Harness<'_, State>| {
            let node = harness.get_by_role_and_label(role, name);
            node.accesskit_node().toggled()
        };
        assert_eq!(toggled(&harness), Some(Toggled::False), "{name}");
        harness.key_press(Key::Tab);
        harness.run_steps(3);
        harness.key_press(Key::Space);
        harness.run_steps(3);
        assert_eq!(toggled(&harness), Some(Toggled::True), "{name}");
    }
    let state = harness.state();
    assert!(state.backup && state.row && state.icons);
}

#[test]
fn a_click_on_the_text_counts_and_a_disabled_one_stays() {
    let mut harness = harness(300.0);
    let rect = harness.get_by_label(BACKUP).rect();
    assert!(rect.width() > 100.0 && rect.height() >= 20.0, "{rect}");
    harness.get_by_label(BACKUP).click();
    harness.run_steps(3);
    assert!(harness.state().backup);
    let off = |data: &mut egui::util::IdTypeMap| data.insert_temp(Id::unique("off"), true);
    harness.ctx.data_mut(off);
    harness.run_steps(3);
    harness.get_by_label(BACKUP).click();
    harness.get_by_label("Icons only").click();
    harness.run_steps(3);
    assert!(harness.state().backup && !harness.state().icons);
    let node = harness.get_by_label(BACKUP);
    assert!(node.accesskit_node().is_disabled());
}

#[test]
fn a_checkbox_has_the_measures_of_the_design() {
    let mut harness = harness(300.0);
    let colors = &theme::PALETTES[0];
    let line =
        |color| move |rect: &egui::epaint::RectShape| rect.stroke == Stroke::new(1.0_f32, color);
    let off = rects(&harness, line(colors.muted));
    assert_eq!(off.len(), 2);
    assert!(off.iter().all(|rect| rect.size() == Vec2::splat(16.0)));
    let first = off[0];
    let place = harness.get_by_label(BACKUP).rect();
    assert_eq!(first.min, place.min + vec2(0.0, 2.0));

    harness.get_by_label(BACKUP).hover();
    harness.run_steps(3);
    assert_eq!(rects(&harness, line(colors.accent_line)), [first]);

    harness.state_mut().backup = true;
    harness.key_press(Key::Tab);
    harness.run_steps(3);
    assert_eq!(rects(&harness, |rect| rect.fill == colors.accent), [first]);
    let ring = Stroke::new(control::RING, colors.accent);
    assert_eq!(
        rects(&harness, |rect| rect.stroke == ring),
        [first.expand(4.0)]
    );
}

#[test]
fn a_switch_has_the_measures_of_the_design() {
    let mut harness = harness(300.0);
    let colors = &theme::PALETTES[0];
    let place = harness.get_by_label("Icons only").rect();
    assert_eq!(place.size(), vec2(40.0, 22.0));
    assert_eq!(rects(&harness, |rect| rect.fill == colors.muted), [place]);
    assert_eq!(
        knob(&harness, colors.card),
        Some(place.min + vec2(11.0, 11.0))
    );
    harness.get_by_label("Icons only").click();
    harness.run_steps(3);
    assert_eq!(rects(&harness, |rect| rect.fill == colors.accent), [place]);
    assert_eq!(
        knob(&harness, colors.on_accent),
        Some(place.min + vec2(29.0, 11.0))
    );
}

#[test]
fn a_long_text_goes_on_below_and_the_box_stays_at_its_first_line() {
    let harness = harness(110.0);
    let place = harness.get_by_label(BACKUP).rect();
    assert!(place.height() > 25.0 && place.right() <= 110.0, "{place}");
    let muted = Stroke::new(1.0_f32, theme::PALETTES[0].muted);
    let first = rects(&harness, |rect| rect.stroke == muted)[0];
    assert_eq!(first.top(), place.top() + 2.0);
}
