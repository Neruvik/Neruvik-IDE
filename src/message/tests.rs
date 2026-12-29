use super::*;
use crate::theme;
use egui::Shape;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const TITLE: &str = "Cannot connect to Docker";
const TEXT: &str = "Check that the service runs on this computer.";

fn harness(width: f32, message: impl Fn() -> Message + 'static) -> Harness<'static, u32> {
    let page = move |ui: &mut Ui, pressed: &mut u32| {
        theme::apply(ui.ctx(), "material");
        if message().show(ui) {
            *pressed += 1;
        }
    };
    let mut harness = Harness::builder()
        .with_size(vec2(width, 300.0))
        .build_ui_state(page, 0);
    harness.run_steps(3);
    harness
}

fn error() -> Message {
    Message::error(TEXT)
        .title(TITLE)
        .action(ActionButton::secondary("Retry"))
}

/// A label also has a node for the run of its text.
fn label<'a>(harness: &'a Harness<'_, u32>, text: &'a str) -> egui_kittest::Node<'a> {
    let mut found = harness.get_all_by_value(text);
    let label = found.find(|node| node.accesskit_node().role() == Kind::Label);
    label.expect("the text of the message")
}

fn card(harness: &Harness<'_, u32>) -> Rect {
    let shapes = harness.output().shapes.iter();
    let mut found = shapes.filter_map(|shape| match &shape.shape {
        Shape::Rect(rect) if rect.corner_radius == egui::CornerRadius::same(8) => Some(rect.rect),
        _ => None,
    });
    found.next().expect("the frame of the message")
}

#[test]
fn an_error_has_its_strip_its_texts_and_the_action_at_the_right() {
    let mut harness = harness(600.0, error);
    let card = card(&harness);
    let title = label(&harness, TITLE).rect();
    let text = label(&harness, TEXT).rect();
    let retry = harness.get_by_label("Retry").rect();
    assert!((title.left() - card.left() - 42.0).abs() < 1.0, "{title:?}");
    assert!(text.top() > title.bottom() && (text.left() - title.left()).abs() < 0.1);
    assert!((retry.center().y - card.center().y).abs() < 1.0);
    assert!((card.right() - retry.right() - 14.0).abs() < 1.0);
    let strip = harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, Shape::Rect(rect)
            if rect.fill == pal().error && (rect.rect.width() - 4.0).abs() < 0.1)
    });
    assert!(strip, "the strip of the tone");
    harness.get_by_label("Retry").click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 1);
}

#[test]
fn a_narrow_panel_has_the_action_below_the_text() {
    let mut harness = harness(260.0, error);
    let card = card(&harness);
    let text = label(&harness, TEXT).rect();
    let retry = harness.get_by_label("Retry").rect();
    assert!(retry.top() >= text.bottom(), "{retry:?} {text:?}");
    assert!((retry.left() - text.left()).abs() < 0.1);
    assert!(card.contains_rect(retry) && card.right() <= 260.0);
    harness.get_by_label("Retry").click();
    harness.run_steps(3);
    assert_eq!(*harness.state(), 1);
}

#[test]
fn a_screen_reader_says_an_error_at_once_and_a_note_only_when_asked() {
    type Make = fn(&'static str) -> Message;
    let cases: [(Make, Kind, Live); 4] = [
        (|text| Message::error(text), Kind::Alert, Live::Assertive),
        (|text| Message::warning(text), Kind::Status, Live::Polite),
        (|text| Message::success(text), Kind::Status, Live::Polite),
        (|text| Message::info(text), Kind::Note, Live::Off),
    ];
    for (make, role, live) in cases {
        let harness = harness(500.0, move || {
            make(TEXT).action(ActionButton::secondary("Retry"))
        });
        let text = label(&harness, TEXT);
        let node = text.accesskit_node();
        assert_eq!(node.live(), live, "{role:?}");
        let mut above = node.parent();
        while let Some(parent) = above.filter(|parent| parent.role() != role) {
            above = parent.parent();
        }
        assert!(above.is_some(), "no {role:?} around the text");
        // The action is not read with it.
        let action = harness.get_by_label("Retry");
        assert_eq!(action.accesskit_node().live(), Live::Off);
    }
}

#[test]
fn a_long_text_scrolls_and_lines_can_follow_it() {
    let long = "error: something went wrong\n".repeat(60);
    let harness = harness(500.0, move || Message::error(&long).code().highest(140.0));
    let height = card(&harness).height();
    assert!((140.0..190.0).contains(&height), "{height}");
}
