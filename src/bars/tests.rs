#![expect(
    clippy::disallowed_methods,
    reason = "plain widgets stand for what is around the component"
)]

use super::*;
use crate::theme;
use egui::{Color32, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

struct State {
    side: Side,
    labels: bool,
    open: Vec<usize>,
    menus: Vec<usize>,
}

const NAMES: [&str; 3] = ["Project", "Git", "Problems"];
const SETTINGS: usize = 9;

fn panel(value: usize) -> Id {
    Id::unique(("test-panel", value))
}

fn harness(side: Side, labels: bool) -> Harness<'static, State> {
    let page = |ui: &mut Ui, state: &mut State| {
        theme::apply(ui.ctx(), "material");
        let button = |value: usize| {
            let button = BarButton::new(value, PanelIcon::Gear, NAMES[value]);
            button.panel(state.open.contains(&value), panel(value))
        };
        let errors = button(2).count(3, true, "Problems, 3 errors");
        let git = button(1).news("Git, new changes");
        let bar = ButtonBar::new("Panels", state.side)
            .labels(state.labels)
            .group([button(0)])
            .group([git, errors])
            .end([BarButton::new(SETTINGS, PanelIcon::Gear, "Settings")]);
        let size = match (state.side, state.labels) {
            (Side::Bottom, _) => vec2(600.0, bar::BUTTON),
            (_, true) => vec2(bar::LABELED.x, 400.0),
            (_, false) => vec2(bar::ICON.x, 400.0),
        };
        let used = ui.allocate_ui(size, |ui| {
            ui.set_min_size(size);
            bar.show(ui, None)
        });
        for used in used.inner {
            if used.menu {
                state.menus.push(used.value);
            }
            if used.response.clicked() {
                if state.open.contains(&used.value) {
                    state.open.retain(|open| *open != used.value);
                } else {
                    state.open.push(used.value);
                }
            }
        }
        let _ = ui.button("After");
    };
    let state = State {
        side,
        labels,
        open: vec![0],
        menus: Vec::new(),
    };
    let mut harness = Harness::builder()
        .with_size(vec2(640.0, 460.0))
        .build_ui_state(page, state);
    harness.run_steps(3);
    harness
}

fn press(harness: &mut Harness<'_, State>, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(3);
}

fn focused(harness: &Harness<'_, State>) -> Option<String> {
    let node = harness.query_by(|node| node.is_focused() && node.role() != Kind::Window);
    node.and_then(|node| node.accesskit_node().label())
}

fn rects(harness: &Harness<'_, State>, fill: Color32) -> Vec<Rect> {
    let shapes = harness.output().shapes.iter();
    let rects = shapes.filter_map(|shape| match &shape.shape {
        Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
        _ => None,
    });
    rects.collect()
}

#[test]
fn a_screen_reader_hears_which_panels_are_open() {
    for (side, orientation) in [
        (Side::Left, Orientation::Vertical),
        (Side::Right, Orientation::Vertical),
        (Side::Bottom, Orientation::Horizontal),
    ] {
        let harness = harness(side, true);
        let bar = harness.get_by_role_and_label(Kind::Toolbar, "Panels");
        let bar = bar.accesskit_node();
        assert_eq!(bar.data().orientation(), Some(orientation));
        for (name, expanded) in [
            ("Project", Some(true)),
            ("Git, new changes", Some(false)),
            ("Problems, 3 errors", Some(false)),
            ("Settings", None),
        ] {
            let button = harness.get_by_role_and_label(Kind::Button, name);
            let button = button.accesskit_node();
            assert_eq!(button.data().is_expanded(), expanded, "{name}");
            let controls = button.data().controls();
            let panel = panel(0).accesskit_id();
            let expected: &[_] = if name == "Project" { &[panel] } else { &[] };
            assert_eq!(controls, expected, "{name}");
        }
    }
}

#[test]
fn a_bar_is_one_stop_and_the_arrows_along_it_move() {
    for (side, next, across) in [
        (Side::Left, Key::ArrowDown, Key::ArrowRight),
        (Side::Bottom, Key::ArrowRight, Key::ArrowDown),
    ] {
        let mut harness = harness(side, true);
        let none = Modifiers::NONE;
        press(&mut harness, none, Key::Tab);
        assert_eq!(focused(&harness).as_deref(), Some("Project"));
        press(&mut harness, none, next);
        assert_eq!(focused(&harness).as_deref(), Some("Git, new changes"));
        press(&mut harness, none, Key::Enter);
        assert_eq!(harness.state().open, [0, 1]);
        press(&mut harness, none, Key::Space);
        assert_eq!(harness.state().open, [0]);
        press(&mut harness, none, Key::End);
        assert_eq!(focused(&harness).as_deref(), Some("Settings"));
        press(&mut harness, none, next);
        assert_eq!(focused(&harness).as_deref(), Some("Project"));
        press(&mut harness, none, next);
        press(&mut harness, none, Key::Tab);
        assert_eq!(focused(&harness).as_deref(), Some("After"));
        // Back to the button that was used last.
        press(&mut harness, Modifiers::SHIFT, Key::Tab);
        assert_eq!(focused(&harness).as_deref(), Some("Git, new changes"));
        // The other arrows are not keys of this bar.
        press(&mut harness, none, across);
        assert_ne!(focused(&harness).as_deref(), Some("Problems, 3 errors"));
    }
}

#[test]
fn the_keyboard_opens_the_menu_of_a_panel() {
    let mut harness = harness(Side::Left, true);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert!(has_focus(&harness.ctx));
    press(&mut harness, Modifiers::SHIFT, Key::F10);
    press(&mut harness, Modifiers::NONE, Key::Menu);
    assert_eq!(harness.state().menus, [0, 0]);
    // What has no panel has no menu.
    press(&mut harness, Modifiers::NONE, Key::End);
    press(&mut harness, Modifiers::SHIFT, Key::F10);
    assert_eq!(harness.state().menus, [0, 0]);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert!(!has_focus(&harness.ctx));
}

#[test]
fn the_buttons_have_the_measures_of_the_design() {
    let colors = &theme::PALETTES[0];
    for (side, labels, size) in [
        (Side::Left, true, vec2(60.0, 48.0)),
        (Side::Left, false, vec2(40.0, 36.0)),
        (Side::Right, false, vec2(40.0, 36.0)),
    ] {
        let harness = harness(side, labels);
        let project = harness.get_by_label("Project").rect();
        assert_eq!(project.size(), size);
        assert_eq!(rects(&harness, colors.active), [project]);
        let mark = rects(&harness, colors.accent);
        assert_eq!(mark[0].size(), vec2(2.0, size.y - 16.0));
        let edge = if side == Side::Left {
            mark[0].left() - project.left()
        } else {
            project.right() - mark[0].right()
        };
        assert_eq!(edge, 0.0, "{side:?}");
        // Settings stay at the other end.
        let settings = harness.get_by_label("Settings").rect();
        assert!((settings.bottom() - project.top() - 400.0).abs() <= bar::SPACING);
    }
    for labels in [true, false] {
        let harness = harness(Side::Bottom, labels);
        let project = harness.get_by_label("Project").rect();
        assert_eq!(project.height(), 26.0);
        let mark = rects(&harness, colors.accent)[0];
        assert_eq!((mark.top(), mark.height()), (project.top(), 2.0));
        assert_eq!(rects(&harness, colors.error)[0].size(), vec2(20.0, 18.0));
        if !labels {
            assert_eq!(project.width(), 34.0);
            let problems = harness.get_by_label("Problems, 3 errors").rect();
            assert_eq!(problems.width(), 58.0);
        }
    }
}

#[test]
fn a_bar_without_room_scrolls_and_keeps_its_end() {
    let page = |ui: &mut Ui, (): &mut ()| {
        let buttons = (0..20_usize).map(|value| {
            let button = BarButton::new(value, PanelIcon::Gear, format!("Panel {value}"));
            button.panel(false, panel(value))
        });
        let end = BarButton::new(99, PanelIcon::Gear, "Settings");
        let bar = ButtonBar::new("Panels", Side::Left)
            .group(buttons)
            .end([end]);
        ui.set_max_size(vec2(60.0, 280.0));
        bar.show(ui, None);
    };
    let mut harness = Harness::builder()
        .with_size(vec2(100.0, 300.0))
        .build_ui_state(page, ());
    harness.run_steps(3);
    let settings = harness.get_by_label("Settings").rect();
    assert!(settings.bottom() <= 300.0);
    harness.get_by_label("Panel 0").focus();
    harness.run_steps(3);
    harness.key_press(Key::End);
    harness.run_steps(3);
    harness.key_press(Key::ArrowUp);
    harness.run_steps(40);
    let last = harness.get_by_label("Panel 19").rect();
    assert!(last.bottom() <= settings.top(), "{last} {settings}");
}
