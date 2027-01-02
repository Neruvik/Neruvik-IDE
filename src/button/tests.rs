use super::*;
use crate::theme;
use egui::accesskit::Toggled;
use egui::pos2;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const LABEL: &str = "Same";

type Make = fn(String) -> ActionButton;

const KINDS: [Make; 5] = [
    ActionButton::primary,
    ActionButton::secondary,
    ActionButton::quiet,
    ActionButton::danger,
    ActionButton::danger_outlined,
];

fn harness<'a>(mut page: impl FnMut(&mut Ui) + 'a) -> Harness<'a> {
    let mut harness = Harness::new_ui(move |ui| {
        theme::apply(ui.ctx(), "material");
        page(ui);
    });
    harness.run_steps(3);
    harness
}

fn sizes(harness: &Harness<'_>) -> Vec<Vec2> {
    let nodes = harness.get_all_by_label(LABEL);
    nodes.map(|node| node.rect().size()).collect()
}

#[test]
fn every_kind_and_state_has_the_same_shape_whatever_is_around_it() {
    for (size, height) in [
        (Size::Normal, 32.0),
        (Size::Toolbar, 28.0),
        (Size::Row, 24.0),
    ] {
        let harness = harness(|ui| {
            let buttons = |ui: &mut Ui| {
                for kind in KINDS {
                    for enabled in [true, false] {
                        let mut button = kind(LABEL.into()).enabled(enabled);
                        button.size = size;
                        ui.add(button);
                    }
                }
            };
            buttons(ui);
            ui.spacing_mut().button_padding = vec2(1.0, 0.0);
            ui.spacing_mut().interact_size.y = 16.0;
            buttons(ui);
        });
        let sizes = sizes(&harness);
        assert_eq!(sizes.len(), 20);
        assert!(sizes.iter().all(|size| *size == sizes[0]), "{sizes:?}");
        assert_eq!(sizes[0].y, height);
    }
}

#[test]
fn an_icon_and_the_circle_of_a_busy_button_take_the_room_of_the_design() {
    let harness = harness(|ui| {
        ui.add(ActionButton::secondary(LABEL));
        ui.add(ActionButton::secondary(LABEL).icon(MenuIcon::Plus));
        ui.add(ActionButton::secondary(LABEL).busy(true));
        ui.add(ActionButton::secondary(LABEL).min_width(200.0));
    });
    let widths: Vec<_> = sizes(&harness).iter().map(|size| size.x).collect();
    assert!((widths[1] - widths[0] - 20.0).abs() < 0.1, "{widths:?}");
    assert!((widths[2] - widths[0] - 20.0).abs() < 0.1, "{widths:?}");
    assert_eq!(widths[3], 200.0);
}

#[test]
fn a_long_label_is_cut_where_it_would_wrap_and_keeps_its_name() {
    let label = "A label that is much longer than the room there is for it";
    let harness = harness(|ui| {
        ui.set_max_width(120.0);
        ui.add(ActionButton::secondary(label));
    });
    let rect = harness.get_by_label(label).rect();
    assert_eq!(rect.height(), control::HEIGHT);
    assert!(rect.width() <= 120.5, "{rect:?}");
}

#[test]
fn in_a_row_that_wraps_a_button_goes_to_the_next_row_whole() {
    let harness = harness(|ui| {
        ui.set_max_width(150.0);
        ui.horizontal_wrapped(|ui| {
            ui.add(ActionButton::secondary("Something long"));
            ui.add(ActionButton::secondary(LABEL));
            ui.add(ActionButton::secondary(LABEL));
        });
    });
    let nodes: Vec<_> = harness.get_all_by_label(LABEL).map(|n| n.rect()).collect();
    let first = harness.get_by_label("Something long").rect();
    assert!(nodes[0].top() > first.top(), "{nodes:?}");
    assert_eq!(nodes[0].width(), nodes[1].width());
}

#[test]
fn an_icon_button_is_a_square_with_a_name() {
    let harness = harness(|ui| {
        ui.add(IconButton::new(MenuIcon::Search, LABEL).normal());
        ui.add(IconButton::new(MenuIcon::Search, LABEL));
        ui.add(IconButton::new(MenuIcon::Search, LABEL).row());
        ui.add(IconButton::close(LABEL).selected(true));
        ui.add(IconButton::close(LABEL).enabled(false));
    });
    let heights = [32.0, 28.0, 24.0, 28.0, 28.0];
    assert_eq!(sizes(&harness), heights.map(Vec2::splat));
}

#[test]
fn the_tree_has_the_role_the_name_and_the_state() {
    let harness = harness(|ui| {
        ui.add(ActionButton::primary("Save"));
        ui.add(ActionButton::primary("Off").enabled(false));
        ui.add(ActionButton::primary("Saving").busy(true));
        ui.add(ActionButton::secondary("Run").name("Run the chosen test"));
        ui.add(IconButton::close("Close"));
        ui.add(IconButton::close("Pressed").selected(true));
        ui.add(IconButton::close("Not pressed").selected(false));
    });
    let state = |name: &str| {
        let node = harness.get_by_label(name);
        let node = node.accesskit_node();
        assert_eq!(node.role(), Role::Button, "{name}");
        let busy = node.data().is_busy();
        (node.is_disabled(), busy, node.toggled())
    };
    assert_eq!(state("Save"), (false, false, None));
    assert_eq!(state("Off"), (true, false, None));
    assert_eq!(state("Saving"), (true, true, None));
    assert_eq!(state("Run the chosen test"), (false, false, None));
    assert_eq!(state("Close"), (false, false, None));
    assert_eq!(state("Pressed"), (false, false, Some(Toggled::True)));
    assert_eq!(state("Not pressed"), (false, false, Some(Toggled::False)));
}

/// The rings on the page: outlines without a fill, as wide as the design says.
fn rings(harness: &Harness<'_>) -> Vec<(Rect, Color32)> {
    let shapes = harness.output().shapes.iter();
    let rings = shapes.filter_map(|clipped| match &clipped.shape {
        Shape::Rect(rect)
            if rect.stroke.width == control::RING && rect.fill == Color32::TRANSPARENT =>
        {
            Some((rect.rect, rect.stroke.color))
        }
        _ => None,
    });
    rings.collect()
}

#[test]
fn the_keyboard_shows_a_ring_and_presses_but_not_what_is_busy() {
    let pressed = std::cell::RefCell::new(Vec::new());
    let mut harness = harness(|ui| {
        for name in ["first", "busy", "off", "icon"] {
            let response = match name {
                "icon" => ui.add(IconButton::close(name)),
                _ => ui.add(
                    ActionButton::secondary(name)
                        .busy(name == "busy")
                        .enabled(name != "off"),
                ),
            };
            if response.clicked() {
                pressed.borrow_mut().push(name);
            }
        }
    });
    assert_eq!(rings(&harness), []);
    // What is off is passed over.
    for name in ["first", "busy", "icon"] {
        harness.key_press(egui::Key::Tab);
        harness.run_steps(2);
        let node = harness.get_by_label(name);
        assert!(node.accesskit_node().is_focused(), "{name}");
        let around = node.rect().expand(control::RING_GAP + control::RING);
        let accent = theme::PALETTES[0].accent;
        assert_eq!(rings(&harness), [(around, accent)], "{name}");
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
    }
    harness.get_by_label("busy").click();
    harness.run_steps(2);
    drop(harness);
    assert_eq!(*pressed.borrow(), ["first", "icon"]);
}

#[test]
fn a_menu_opens_below_its_button() {
    let mut harness = harness(|ui| {
        ActionButton::secondary("More").menu(ui, |ui| {
            ui.label("Entry");
        });
    });
    assert!(harness.query_by_label("Entry").is_none());
    harness.get_by_label("More").click();
    harness.run_steps(3);
    let entry = harness.get_by_label("Entry").rect();
    assert!(entry.top() >= harness.get_by_label("More").rect().bottom());
}

#[test]
fn the_ring_stands_out_in_every_theme() {
    fn luminance(color: Color32) -> f32 {
        let color = egui::Rgba::from(color);
        0.2126 * color.r() + 0.7152 * color.g() + 0.0722 * color.b()
    }
    for palette in &theme::PALETTES {
        for behind in [
            palette.base,
            palette.side,
            palette.panel,
            palette.chrome,
            palette.card,
        ] {
            let (a, b) = (luminance(palette.accent), luminance(behind));
            let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(
                contrast >= 3.0,
                "{}: {contrast} on {behind:?}",
                palette.name
            );
        }
    }
}

/// Both buttons in rows laid out by hand: one as high as they are, and one as low as a line.
fn placed(ui: &mut Ui, height: f32) {
    let row = Rect::from_min_size(pos2(20.0, 20.0), vec2(60.0, height));
    let button = ActionButton::secondary("Unstage the whole hunk").row();
    let _ = button.show_at(ui, Id::unique("text"), row);
    let place = row.translate(vec2(0.0, 60.0)).with_max_x(20.0 + height);
    let button = IconButton::new(MenuIcon::Filter, "Filter").row();
    let _ = button.show_at(ui, Id::unique("icon"), place);
}

#[test]
fn in_a_row_laid_out_by_hand_buttons_keep_their_place_name_and_state() {
    let harness = harness(|ui| {
        placed(ui, 24.0);
        let place = Rect::from_min_size(pos2(20.0, 140.0), vec2(28.0, 28.0));
        let next = IconButton::new(MenuIcon::ChevronDown, "Next change").enabled(false);
        let _ = next.show_at(ui, Id::unique("next"), place);
        let place = Rect::from_min_size(pos2(20.0, 180.0), vec2(90.0, 32.0));
        let apply = ActionButton::primary("Apply").enabled(false);
        let _ = apply.show_at(ui, Id::unique("apply"), place);
    });
    let text = harness.get_by_label("Unstage the whole hunk");
    assert_eq!(text.rect().size(), vec2(60.0, 24.0));
    assert!(!text.accesskit_node().is_disabled());
    for name in ["Next change", "Apply"] {
        let node = harness.get_by_label(name);
        assert_eq!(node.accesskit_node().role(), Role::Button);
        assert!(node.accesskit_node().is_disabled(), "{name}");
    }
}

#[test]
fn a_row_as_low_as_a_line_has_the_ring_inside() {
    for (height, out) in [(24.0, 4.0), (20.0, 0.0)] {
        let mut harness = harness(move |ui| placed(ui, height));
        for name in ["Unstage the whole hunk", "Filter"] {
            harness.key_press(egui::Key::Tab);
            harness.run_steps(3);
            let place = harness.get_by_label(name).rect();
            let rings = rings(&harness);
            assert_eq!(rings.len(), 1, "{name}");
            assert_eq!(rings[0].0, place.expand(out), "{name}");
        }
    }
}

#[test]
fn a_hint_leaves_the_name_as_it_is() {
    let harness = harness(|ui| {
        ui.add(IconButton::new(MenuIcon::CollapseAll, "Collapse").hint("Folds what is the same"));
    });
    assert!(harness.query_by_label("Collapse").is_some());
    assert!(harness.query_by_label("Folds what is the same").is_none());
}

#[test]
fn a_toggle_says_whether_it_is_on_and_keeps_its_size() {
    let harness = harness(|ui| {
        ui.add(ActionButton::toggle("Blame", true).toolbar());
        ui.add(ActionButton::toggle("Trace", false).toolbar());
        ui.add(ActionButton::toggle("Trace 2", true).toolbar());
        ui.add(ActionButton::toggle("Trace 3", false).toolbar());
    });
    let toggled = |name| harness.get_by_label(name).accesskit_node().toggled();
    assert_eq!(toggled("Blame"), Some(Toggled::True));
    assert_eq!(toggled("Trace"), Some(Toggled::False));
    let height = |name| harness.get_by_label(name).rect().height();
    assert_eq!((height("Blame"), height("Trace")), (28.0, 28.0));
    for palette in &theme::PALETTES {
        // What is on must not be told by the color of its text alone.
        assert_ne!(palette.active, palette.card, "{}", palette.id);
        assert_ne!(palette.accent, palette.line, "{}", palette.id);
    }
}

#[test]
fn a_split_button_has_an_action_and_a_menu() {
    let pressed = std::cell::RefCell::new(Vec::new());
    let ready = std::cell::RefCell::new(false);
    let mut harness = harness(|ui| {
        ui.set_max_width(200.0);
        let commit = SplitButton::primary("Commit", "More ways").enabled(*ready.borrow());
        let commit = commit.show(ui, |ui| {
            if crate::menu::Item::new("Commit and Push").chosen(ui) {
                pressed.borrow_mut().push("push");
            }
        });
        if commit.clicked() {
            pressed.borrow_mut().push("commit");
        }
    });
    let action = harness.get_by_label("Commit").rect();
    let more = harness.get_by_label("More ways").rect();
    assert_eq!((action.width() + more.width(), more.width()), (200.0, 32.0));
    assert_eq!((action.right(), action.height()), (more.left(), 32.0));
    let is_expanded = |harness: &Harness<'_>| {
        let node = harness.get_by_label("More ways").accesskit_node();
        node.data().is_expanded()
    };
    assert_eq!(is_expanded(&harness), Some(false));

    // Only the action is off.
    harness.get_by_label("Commit").click();
    harness.run_steps(3);
    assert!(
        harness
            .get_by_label("Commit")
            .accesskit_node()
            .is_disabled()
    );
    harness.get_by_label("More ways").click();
    harness.run_steps(4);
    assert_eq!(is_expanded(&harness), Some(true));
    harness.get_by_label("Commit and Push").click();
    harness.run_steps(4);
    *ready.borrow_mut() = true;
    harness.run_steps(2);
    harness.get_by_label("Commit").click();
    harness.run_steps(3);
    drop(harness);
    assert_eq!(*pressed.borrow(), ["push", "commit"]);
}

#[test]
fn the_main_icon_button_is_as_high_as_the_others_and_says_its_name() {
    let harness = harness(|ui| {
        ui.add(
            IconButton::new(MenuIcon::ArrowUp, "Send")
                .primary()
                .enabled(false),
        );
        ui.add(IconButton::stop("Stop").outlined());
    });
    for name in ["Send", "Stop"] {
        let size = harness.get_by_label(name).rect().size();
        assert_eq!(size, vec2(28.0, 28.0), "{name}");
    }
    assert!(harness.get_by_label("Send").accesskit_node().is_disabled());
}
