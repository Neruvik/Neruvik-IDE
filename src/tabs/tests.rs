use super::*;
use crate::theme::{self, control};
use egui::accesskit::Node;
use egui::{Key, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

#[derive(Default)]
struct State {
    selected: usize,
    disabled: bool,
}

const TITLES: [&str; 3] = ["Changes", "History", "Tests"];

fn harness(width: f32) -> Harness<'static, State> {
    let page = |ui: &mut Ui, state: &mut State| {
        theme::apply(ui.ctx(), "material");
        if state.disabled {
            ui.disable();
        }
        let tabs = [
            Tab::new(0, TITLES[0]).count(12),
            Tab::new(1, TITLES[1]).count(0),
            Tab::new(2, TITLES[2])
                .badge("3", true)
                .name("Tests, 3 errors"),
        ];
        let shown = TabStrip::new("Git", tabs).show(ui, &mut state.selected);
        panel(ui, shown.selected, |ui| {
            let _ = ui.button("Inside");
        });
    };
    let mut harness = Harness::builder()
        .with_size(vec2(width, 120.0))
        .build_ui_state(page, State::default());
    harness.run_steps(3);
    harness
}

fn press(harness: &mut Harness<'_, State>, key: Key) {
    harness.key_press(key);
    harness.run_steps(3);
}

fn focused(harness: &Harness<'_, State>) -> String {
    let node = harness.get_by(|node| node.is_focused() && node.role() != Kind::Window);
    let node = node.accesskit_node();
    node.label().unwrap_or_default()
}

fn data<R>(harness: &Harness<'_, State>, role: Kind, name: &str, read: fn(&Node) -> R) -> R {
    let node = harness.get_by(|node| node.role() == role && node.label().as_deref() == Some(name));
    read(node.accesskit_node().data())
}

#[test]
fn the_tree_says_which_tab_is_selected_and_where_each_one_is() {
    let harness = harness(400.0);
    let size = data(&harness, Kind::TabList, "Git", Node::size_of_set);
    assert_eq!(size, Some(3));
    let names = ["Changes, 12", "History", "Tests, 3 errors"];
    for (index, name) in names.into_iter().enumerate() {
        let state = data(&harness, Kind::Tab, name, |node| {
            (node.is_selected(), node.position_in_set(), node.toggled())
        });
        assert_eq!(state, (Some(index == 0), Some(index), None), "{name}");
    }
    // The panel is named after its tab, and has what is in it.
    let panel = harness.get_by(|node| node.role() == Kind::TabPanel);
    let panel = panel.accesskit_node();
    assert_eq!(panel.label().as_deref(), Some("Changes, 12"));
    let inside = harness.get_by_label("Inside");
    let mut above = inside.accesskit_node().parent();
    while let Some(node) = above.filter(|node| node.role() != Kind::TabPanel) {
        above = node.parent();
    }
    assert_eq!(above.map(|node| node.id()), Some(panel.id()));
}

#[test]
fn the_strip_is_one_stop_and_arrows_move_in_it() {
    let mut harness = harness(400.0);
    press(&mut harness, Key::Tab);
    assert_eq!(focused(&harness), "Changes, 12");
    press(&mut harness, Key::ArrowRight);
    assert_eq!(focused(&harness), "History");
    // Only Enter and Space select.
    assert_eq!(harness.state().selected, 0);
    press(&mut harness, Key::Enter);
    assert_eq!(harness.state().selected, 1);
    press(&mut harness, Key::End);
    assert_eq!(focused(&harness), "Tests, 3 errors");
    press(&mut harness, Key::ArrowRight);
    assert_eq!(focused(&harness), "Changes, 12");
    press(&mut harness, Key::ArrowLeft);
    press(&mut harness, Key::Space);
    assert_eq!(harness.state().selected, 2);
    press(&mut harness, Key::Home);
    assert_eq!(focused(&harness), "Changes, 12");
    press(&mut harness, Key::Tab);
    assert_eq!(focused(&harness), "Inside");
    // Back in the strip the focus is on the selected tab, not on the one it left.
    harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
    harness.run_steps(3);
    assert_eq!(focused(&harness), "Tests, 3 errors");
}

#[test]
fn a_screen_reader_can_go_to_a_tab_that_the_tab_key_passes_over() {
    let mut harness = harness(400.0);
    harness.get_by_label("History").focus();
    harness.run_steps(3);
    assert_eq!(focused(&harness), "History");
}

#[test]
fn a_tab_has_the_measures_of_the_design_in_every_state() {
    let mut harness = harness(400.0);
    let size =
        |harness: &Harness<'_, State>, name| harness.get_by_role_and_label(Kind::Tab, name).rect();
    let before = size(&harness, "History");
    assert_eq!(before.height(), 36.0);
    harness.get_by_label("History").hover();
    harness.run_steps(3);
    let fills = |harness: &Harness<'_, State>, fill: Color32| {
        let shapes = harness.output().shapes.iter();
        let rects = shapes.filter_map(|shape| match &shape.shape {
            Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
            _ => None,
        });
        rects.collect::<Vec<_>>()
    };
    let colors = &theme::PALETTES[0];
    let hover = before.shrink2(vec2(2.0, 4.0));
    assert!(fills(&harness, colors.hover).contains(&hover));
    harness.get_by_label("History").click();
    harness.run_steps(3);
    assert_eq!(harness.state().selected, 1);
    // Selecting moves nothing.
    assert_eq!(size(&harness, "History"), before);
    let line = Rect::from_min_max(
        pos2(before.left() + 8.0, before.bottom() - 2.0),
        pos2(before.right() - 8.0, before.bottom()),
    );
    assert_eq!(fills(&harness, colors.accent), [line]);
    // The number that is a problem is red and round.
    assert_eq!(fills(&harness, colors.error)[0].size(), vec2(18.0, 18.0));

    harness.get_by_role_and_label(Kind::Tab, "History").focus();
    harness.run_steps(3);
    let ring = harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, Shape::Rect(rect)
            if rect.stroke == Stroke::new(control::RING, colors.accent) && rect.rect == hover)
    });
    assert!(ring);

    harness.state_mut().disabled = true;
    harness.run_steps(3);
    let tab = harness.get_by_role_and_label(Kind::Tab, "History");
    assert!(tab.accesskit_node().is_disabled());
}

#[test]
fn tabs_get_closer_before_any_of_them_goes_out_of_sight() {
    let width = |harness: &Harness<'_, State>| {
        let tab = harness.get_by_role_and_label(Kind::Tab, "Tests, 3 errors");
        (tab.rect().width(), tab.rect().right())
    };
    let (roomy, end) = width(&harness(400.0));
    let (tight, right) = width(&harness(end));
    assert!(tight < roomy && right <= end, "{tight} {roomy} {right}");
}

#[test]
fn tabs_without_room_scroll_to_the_one_with_the_focus() {
    let mut harness = harness(150.0);
    let last = |harness: &Harness<'_, State>| harness.get_by_label("Tests, 3 errors").rect();
    assert!(last(&harness).right() > 150.0);
    press(&mut harness, Key::Tab);
    press(&mut harness, Key::End);
    harness.run_steps(40);
    assert!(last(&harness).right() <= 150.0, "{:?}", last(&harness));
}
