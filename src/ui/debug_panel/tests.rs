use super::*;
use crate::debugger::tests::{session, stop};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use serde_json::json;

struct Page {
    session: Session,
    outside: bool,
    points: Points,
    click: Option<Click>,
}

fn page(wide: bool) -> Harness<'static, Page> {
    let root = std::env::temp_dir();
    let mut session = session(Path::new(&root));
    let locals = |total: &str| {
        json!([
            {"name": "self", "value": "Cart", "type": "Cart", "variablesReference": 5},
            {"name": "total", "value": total, "type": "float"},
        ])
    };
    stop(&mut session, &locals("1.5"));
    session.command("next");
    stop(&mut session, &locals("214.5"));
    let page = Page {
        session,
        outside: false,
        points: Points::default(),
        click: None,
    };
    let draw = move |ui: &mut Ui, page: &mut Page| {
        crate::theme::apply(ui.ctx(), "material");
        ui.spacing_mut().item_spacing.y = 0.0;
        let click = if wide {
            beside(ui, &page.session, page.outside, &page.points)
        } else {
            below(ui, &page.session, page.outside, &page.points)
        };
        page.click = click.or(page.click.take());
    };
    let size = vec2(if wide { 900.0 } else { 340.0 }, 320.0);
    let mut harness = Harness::builder()
        .with_size(size)
        .build_ui_state(draw, page);
    harness.run_steps(3);
    harness
}

#[test]
fn frames_from_outside_are_one_row_and_changed_values_say_so() {
    for wide in [true, false] {
        let mut harness = page(wide);
        harness.get_by_label("total, app.py:9");
        assert!(harness.query_by_label("sum, runpy.py:3").is_none());
        harness.get_by_label("total, 214.5, float, changed");
        harness.get_by_label("2 frames outside the project").click();
        harness.run_steps(3);
        assert!(matches!(harness.state().click, Some(Click::Outside)));
        harness.state_mut().outside = true;
        harness.run_steps(2);
        harness.get_by_label("sum, runpy.py:3").click();
        harness.run_steps(3);
        assert!(matches!(harness.state().click, Some(Click::Frame(0))));
    }
}

#[test]
fn the_arrow_keys_open_a_variable() {
    let mut harness = page(true);
    let row = harness.get_by_label("self, Cart, Cart");
    assert_eq!(row.accesskit_node().data().is_expanded(), Some(false));
    row.focus();
    harness.run_steps(2);
    harness.key_press(Key::ArrowRight);
    harness.run_steps(3);
    assert!(matches!(harness.state().click, Some(Click::Toggle(1))));
}

#[test]
fn the_steps_keep_their_places() {
    let places = |mood: Mood| {
        let draw = move |ui: &mut Ui| {
            crate::theme::apply(ui.ctx(), "material");
            ui.horizontal(|ui| steps(ui, mood, true, false));
        };
        let mut harness = Harness::new_ui(draw);
        harness.run_steps(3);
        ["Step over", "Step into", "Step out", "Pause", "Stop"]
            .map(|name| harness.get_by_label(name).rect())
    };
    let stopped = places(Mood::Stopped);
    for mood in [Mood::Waits, Mood::Runs, Mood::Ended] {
        assert_eq!(places(mood), stopped);
    }
}
