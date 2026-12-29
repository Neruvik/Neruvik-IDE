use super::*;
use crate::theme;
use egui::accesskit::{Invalid, Role as Kind};
use egui::{Color32, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

#[derive(Default)]
struct State {
    branch: String,
    filter: String,
    message: String,
    problem: Option<&'static str>,
    changes: usize,
}

const WHY: &str = "A name cannot contain spaces.";

fn harness() -> Harness<'static, State> {
    let page = |ui: &mut Ui, state: &mut State| {
        theme::apply(ui.ctx(), "material");
        let branch = TextField::new(&mut state.branch).hint("Branch name");
        let branch = branch.width(216.0).invalid(state.problem.is_some());
        let branch = ui.add(branch);
        if let Some(why) = state.problem {
            problem(ui, &branch, why);
        }
        let filter = TextField::search(&mut state.filter).hint("Filter");
        if ui.add(filter.width(216.0)).changed() {
            state.changes += 1;
        }
        let message = TextField::new(&mut state.message).name("Message");
        ui.add(message.rows(3).width(216.0));
    };
    let mut harness = Harness::builder()
        .with_size(vec2(300.0, 260.0))
        .build_ui_state(page, State::default());
    harness.run_steps(3);
    harness
}

fn shapes(harness: &Harness<'_, State>, fits: impl Fn(&RectShape) -> bool) -> Vec<Rect> {
    let shapes = harness.output().shapes.iter();
    let rects = shapes.filter_map(|shape| match &shape.shape {
        Shape::Rect(rect) if fits(rect) => Some(rect.rect),
        _ => None,
    });
    rects.collect()
}

fn lined(harness: &Harness<'_, State>, color: Color32) -> Vec<Rect> {
    let line = Stroke::new(1.0_f32, color);
    shapes(harness, |rect| rect.stroke == line)
}

fn text(harness: &Harness<'_, State>, wanted: &str) -> (Rect, Color32) {
    let found = harness
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Text(text) if text.galley.text() == wanted => {
                let format = text.galley.job.sections.first();
                let color = text.override_text_color;
                let color = color.or(format.map(|section| section.format.color));
                Some((
                    shape.shape.visual_bounding_rect(),
                    color.unwrap_or(text.fallback_color),
                ))
            }
            _ => None,
        });
    found.unwrap_or_else(|| panic!("no text {wanted}"))
}

#[test]
fn a_field_has_the_measures_of_the_design() {
    let mut harness = harness();
    let colors = &theme::PALETTES[0];
    let fields = shapes(&harness, |rect| rect.fill == colors.card);
    assert_eq!(fields.len(), 3);
    assert!(
        fields[..2]
            .iter()
            .all(|rect| rect.size() == vec2(216.0, 32.0)),
        "{fields:?}"
    );
    assert!(
        fields[2].height() > 50.0 && fields[2].width() > 215.0,
        "{fields:?}"
    );
    assert_eq!(lined(&harness, colors.line), fields);

    let (hint, color) = text(&harness, "Branch name");
    assert!(
        (hint.left() - fields[0].left() - 12.0).abs() < 2.0,
        "{hint}"
    );
    assert!(
        (hint.center().y - fields[0].center().y).abs() < 3.0,
        "{hint}"
    );
    assert_eq!(color, colors.muted);
    let (hint, _) = text(&harness, "Filter");
    assert!(
        (hint.left() - fields[1].left() - 34.0).abs() < 2.0,
        "{hint}"
    );

    harness.hover_at(fields[0].center());
    harness.run_steps(3);
    assert_eq!(lined(&harness, colors.accent_line), [fields[0]]);
    harness.key_press(Key::Tab);
    harness.run_steps(3);
    let ring = Stroke::new(control::RING, colors.accent);
    assert_eq!(
        shapes(&harness, |rect| rect.stroke == ring),
        [fields[0].expand(1.0)]
    );
}

#[test]
fn a_search_has_a_button_that_clears_it_and_keeps_the_focus() {
    let mut harness = harness();
    assert!(harness.query_by_label("Clear").is_none());
    harness.get_by_label("Filter").focus();
    harness.run_steps(3);
    harness.get_by_label("Filter").type_text("button");
    harness.run_steps(3);
    assert_eq!(harness.state().filter, "button");
    let before = harness.state().changes;

    let field = shapes(&harness, |rect| rect.fill == theme::PALETTES[0].card)[1];
    let clear = harness.get_by_role_and_label(Kind::Button, "Clear");
    let cross = pos2(field.right() - 18.0, field.center().y);
    assert_eq!(clear.rect().center(), cross);
    clear.click();
    harness.run_steps(3);
    assert_eq!(harness.state().filter, "");
    assert_eq!(harness.state().changes, before + 1);
    assert!(harness.get_by_label("Filter").accesskit_node().is_focused());
    assert!(harness.query_by_label("Clear").is_none());

    // Tab goes on to the next field.
    harness.state_mut().filter = "tabs".into();
    harness.run_steps(3);
    harness.key_press(Key::Tab);
    harness.run_steps(3);
    assert!(
        harness
            .get_by_label("Message")
            .accesskit_node()
            .is_focused()
    );
}

#[test]
fn a_problem_is_red_and_a_screen_reader_says_it() {
    let mut harness = harness();
    harness.state_mut().branch = "new buttons".into();
    harness.state_mut().problem = Some(WHY);
    harness.run_steps(3);
    let colors = &theme::PALETTES[0];
    assert_eq!(lined(&harness, colors.error).len(), 1);
    assert_eq!(text(&harness, WHY).1, colors.error);
    let field = harness.get_by(|node| {
        node.role() == Kind::TextInput && node.value().as_deref() == Some("new buttons")
    });
    let node = field.accesskit_node();
    assert_eq!(node.data().invalid(), Some(Invalid::True));
    assert_eq!(node.description().as_deref(), Some(WHY));
}

#[test]
fn a_field_with_several_lines_takes_enter() {
    let mut harness = harness();
    let field = harness.get_by_label("Message");
    field.focus();
    harness.run_steps(3);
    harness.get_by_label("Message").type_text("one");
    harness.key_press(Key::Enter);
    harness.run_steps(3);
    harness.get_by_label("Message").type_text("two");
    harness.run_steps(3);
    assert_eq!(harness.state().message, "one\ntwo");
}
