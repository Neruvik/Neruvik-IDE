#![expect(
    clippy::disallowed_methods,
    reason = "plain widgets stand for what is around the component"
)]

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

/// Tabs that can be closed: their names, whether each is unsaved, and what was asked for.
struct Files {
    names: Vec<&'static str>,
    selected: &'static str,
    /// Closing asks first, and this is what it asks about.
    asks: bool,
    asked: Option<&'static str>,
    dragged: Option<usize>,
    /// Where the room for buttons begins.
    rest: f32,
}

fn files(width: f32, names: &[&'static str]) -> Harness<'static, Files> {
    let page = |ui: &mut Ui, state: &mut Files| {
        theme::apply(ui.ctx(), "material");
        let tabs = state.names.iter().map(|name| {
            Tab::new(*name, *name)
                .about(name)
                .closable(format!("Close {name}"))
                .unsaved(*name == "lib.rs")
        });
        let tabs: Vec<_> = tabs.collect();
        let strip = TabStrip::new("Files", tabs).movable().room(40.0);
        let shown = strip.show_with(ui, &mut state.selected, |_, tabs| {
            state.dragged = tabs.iter().position(Response::dragged).or(state.dragged);
        });
        state.rest = shown.rest.left();
        if let Some(name) = shown.closed {
            if state.asks {
                state.asked = Some(name);
            } else {
                state.names.retain(|other| *other != name);
            }
        }
        let _ = ui.button("Inside");
        if let Some(name) = state.asked
            && ui.button("Discard").clicked()
        {
            state.asked = None;
            state.names.retain(|other| *other != name);
        }
    };
    let state = Files {
        names: names.to_vec(),
        selected: names[0],
        asks: false,
        asked: None,
        dragged: None,
        rest: 0.0,
    };
    let mut harness = Harness::builder()
        .with_size(vec2(width, 120.0))
        .build_ui_state(page, state);
    harness.run_steps(3);
    harness
}

fn focus_of(harness: &Harness<'_, Files>) -> Option<String> {
    let node = harness.query_by(|node| node.is_focused() && node.role() != Kind::Window);
    node.and_then(|node| node.accesskit_node().label())
}

fn key(harness: &mut Harness<'_, Files>, key: Key) {
    harness.key_press(key);
    harness.run_steps(4);
}

const FILES: [&str; 4] = ["main.rs", "lib.rs", "tabs.rs", "last.rs"];

#[test]
fn a_tab_that_can_be_closed_has_the_measures_of_the_design() {
    let page = |ui: &mut Ui, selected: &mut usize| {
        let tab = |value: usize| Tab::new(value, "main.rs").name(value.to_string());
        let tabs = [
            tab(0),
            tab(1).closable("Close 1"),
            tab(2).closable("Close 2").unsaved(true),
            tab(3).icon(|_, _, _| {}),
        ];
        // The strip begins at the left also in a bar that is laid out from the right.
        let layout = Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(vec2(700.0, 36.0), layout, |ui| {
            TabStrip::new("Files", tabs).show(ui, selected);
        });
    };
    let harness = Harness::new_ui_state(page, 0);
    let width = |name: &str| harness.get_by_label(name).rect().width();
    let more = |name: &str| (width(name) - width("0")).round();
    // The button and the dot take the same room, so saving moves nothing.
    assert_eq!(more("1"), 24.0);
    assert_eq!(more("2, unsaved"), 24.0);
    let left = |name: &str| harness.get_by_label(name).rect().left();
    assert!(left("0") < 20.0 && left("0") < left("1"), "{}", left("0"));
    // 16 for the icon, and 8 beside it.
    assert_eq!(more("3"), 24.0);
    let harness = files(800.0, &FILES);
    let dots = |harness: &Harness<'_, Files>| {
        let shapes = harness.output().shapes.iter();
        let dot = |shape: &Shape| match shape {
            Shape::Circle(circle) => circle.fill == theme::PALETTES[0].amber,
            _ => false,
        };
        shapes.filter(|clipped| dot(&clipped.shape)).count()
    };
    assert_eq!(dots(&harness), 1);
}

#[test]
fn the_button_that_closes_is_beside_its_tab_and_not_a_stop_of_the_tab_key() {
    let mut harness = files(800.0, &FILES);
    let close = harness.get_by_label("Close main.rs");
    let close = close.accesskit_node();
    assert_eq!(close.role(), Kind::Button);
    let mut above = close.parent();
    while let Some(node) = above {
        assert_ne!(node.role(), Kind::Tab);
        above = node.parent();
    }
    key(&mut harness, Key::Tab);
    assert_eq!(focus_of(&harness).as_deref(), Some("main.rs"));
    key(&mut harness, Key::Tab);
    assert_eq!(focus_of(&harness).as_deref(), Some("Inside"));
}

#[test]
fn delete_closes_a_tab_and_the_focus_goes_to_the_next_one() {
    let mut harness = files(800.0, &FILES);
    harness.get_by_label("main.rs").focus();
    harness.run_steps(3);
    key(&mut harness, Key::ArrowRight);
    key(&mut harness, Key::ArrowRight);
    key(&mut harness, Key::Delete);
    assert_eq!(harness.state().names, ["main.rs", "lib.rs", "last.rs"]);
    assert_eq!(focus_of(&harness).as_deref(), Some("last.rs"));
    // The last one has only a neighbor before it.
    key(&mut harness, Key::Delete);
    assert_eq!(focus_of(&harness).as_deref(), Some("lib.rs, unsaved"));
    assert_eq!(harness.state().selected, "main.rs");
}

#[test]
fn the_focus_waits_for_the_answer_when_closing_asks_first() {
    let mut harness = files(800.0, &FILES);
    harness.state_mut().asks = true;
    harness.get_by_label("lib.rs, unsaved").focus();
    harness.run_steps(3);
    key(&mut harness, Key::Delete);
    harness.get_by_label("Discard").focus();
    harness.run_steps(3);
    key(&mut harness, Key::Enter);
    assert_eq!(harness.state().names, ["main.rs", "tabs.rs", "last.rs"]);
    assert_eq!(focus_of(&harness).as_deref(), Some("tabs.rs"));
}

#[test]
fn the_mouse_closes_with_the_button_and_with_its_middle_button() {
    let mut harness = files(800.0, &FILES);
    harness.get_by_label("Close main.rs").click();
    harness.run_steps(3);
    assert_eq!(harness.state().names, ["lib.rs", "tabs.rs", "last.rs"]);
    // It is not taken for a click on the tab.
    assert_eq!(harness.state().selected, "main.rs");
    let middle = egui::PointerButton::Middle;
    harness.get_by_label("tabs.rs").click_button(middle);
    harness.run_steps(3);
    harness.get_by_label("Close last.rs").click_accesskit();
    harness.run_steps(3);
    assert_eq!(harness.state().names, ["lib.rs"]);
    assert_eq!(focus_of(&harness), None);
}

#[test]
fn a_long_title_is_cut_and_the_buttons_keep_their_room() {
    let long = "a_file_with_a_name_that_is_much_too_long_for_a_tab.rs";
    let harness = files(300.0, &["main.rs", long, "other.rs", "last.rs"]);
    let width = harness.get_by_label(long).rect().width();
    assert!(width < tab::TITLE + 60.0, "{width}");
    let rest = harness.state().rest;
    assert!(rest <= 300.0 - 40.0, "{rest}");
}

#[test]
fn a_drag_is_told_to_whoever_draws_the_strip() {
    let mut harness = files(800.0, &FILES);
    let from = harness.get_by_label("tabs.rs").rect().left_center() + vec2(15.0, 0.0);
    let button = egui::Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    for event in [
        egui::Event::PointerMoved(from),
        button,
        egui::Event::PointerMoved(from + vec2(60.0, 0.0)),
    ] {
        harness.input_mut().events.push(event);
        harness.step();
    }
    harness.step();
    assert_eq!(harness.state().dragged, Some(2));
}

#[test]
fn a_square_shows_that_a_click_closes_the_tab() {
    let mut harness = files(800.0, &FILES);
    let ink = theme::PALETTES[0].ink;
    let squares = |harness: &Harness<'_, Files>, part: f32| {
        let fill = ink.gamma_multiply(part);
        let shapes = harness.output().shapes.iter();
        let rects = shapes.filter_map(|shape| match &shape.shape {
            Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
            _ => None,
        });
        rects.collect::<Vec<_>>()
    };
    harness.get_by_label("main.rs").hover();
    harness.run_steps(3);
    assert_eq!(squares(&harness, tab::CLOSE_HOVER), []);

    // Also in place of the dot of unsaved changes.
    for name in ["Close main.rs", "Close lib.rs"] {
        let button = harness.get_by_label(name);
        let center = button.rect().center();
        button.hover();
        harness.run_steps(3);
        let square = Rect::from_center_size(center, vec2(20.0, 20.0));
        assert_eq!(squares(&harness, tab::CLOSE_HOVER), [square], "{name}");
    }
    let pos = harness.get_by_label("Close lib.rs").rect().center();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(2);
    assert_eq!(squares(&harness, tab::CLOSE_PRESSED).len(), 1);
}

#[test]
fn a_click_beside_the_square_selects_the_tab() {
    let mut harness = files(800.0, &FILES);
    let tab = harness.get_by_label("tabs.rs").rect();
    let button = harness.get_by_label("Close tabs.rs").rect();
    for pos in [
        pos2(button.center().x, tab.top() + 2.0),
        pos2(button.left() - 3.0, tab.center().y),
    ] {
        harness.state_mut().selected = "main.rs";
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
        }
        harness.run_steps(2);
        assert_eq!(harness.state().selected, "tabs.rs", "{pos:?}");
        assert_eq!(harness.state().names, FILES);
    }
}
