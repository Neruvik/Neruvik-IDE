use super::*;
use crate::debugger::tests::{session, stop};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use serde_json::json;
use std::path::Path;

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
        if matches!(click, Some(Click::Watch(..))) {
            page.points.new_watch = None;
        }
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
    assert!(matches!(harness.state().click, Some(Click::Toggle(2))));
}

#[test]
fn an_expression_is_watched_and_another_one_is_asked() {
    for wide in [true, false] {
        let mut harness = page(wide);
        harness.get_by_label("Watch an expression").click();
        harness.run_steps(3);
        let Some(Click::NewWatch(Some(new))) = harness.state_mut().click.take() else {
            panic!("a field opens");
        };
        harness.state_mut().points.new_watch = Some(new);
        harness.run_steps(1);
        harness.state_mut().points.new_watch = Some(NewWatch {
            text: "total * 2".into(),
            ..NewWatch::default()
        });
        harness.run_steps(2);
        harness.key_press(Key::Enter);
        harness.run_steps(2);
        let click = harness.state_mut().click.take();
        assert!(matches!(click, Some(Click::Watch(None, text)) if text == "total * 2"));

        harness
            .get_by_label("Evaluate an expression\u{2026}")
            .focus();
        harness.run_steps(2);
        harness.event(egui::Event::Text("1".into()));
        harness.run_steps(1);
        let click = harness.state_mut().click.take();
        let Some(Click::Question(question)) = click else {
            panic!("the text is kept");
        };
        assert_eq!(question.text, "1");
        harness.key_press(Key::Enter);
        harness.run_steps(1);
        assert!(matches!(harness.state().click, Some(Click::Ask)));
    }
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
