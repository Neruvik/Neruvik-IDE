#![expect(
    clippy::disallowed_methods,
    reason = "plain widgets stand for what is around the component"
)]

use super::*;
use crate::theme;
use egui::Shape;
use egui::accesskit::Role as Kind;
use egui::epaint::RectShape;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const FEW: [&str; 5] = [
    "main",
    "origin/main",
    "feature/buttons",
    "feature/tabs",
    "release",
];

struct State {
    options: Vec<String>,
    value: String,
    after: String,
    invalid: bool,
}

fn harness(options: &[&str]) -> Harness<'static, State> {
    let page = |ui: &mut Ui, state: &mut State| {
        theme::apply(ui.ctx(), "material");
        let options = state.options.iter().map(|one| {
            let choice = Choice::new(one.clone(), one).enabled(one != "release");
            if one == "release" {
                choice.apart()
            } else {
                choice
            }
        });
        let list = DropDown::new("Remote branch", options).hint("Choose a branch");
        let list = list.width(216.0).invalid(state.invalid);
        list.show(ui, &mut state.value);
        ui.add_space(280.0);
        ui.add(
            TextEdit::singleline(&mut state.after)
                .id(Id::unique("after"))
                .hint_text("After"),
        );
    };
    let state = State {
        options: options.iter().map(|one| (*one).to_owned()).collect(),
        value: "origin/main".into(),
        after: String::new(),
        invalid: false,
    };
    let mut harness = Harness::builder()
        .with_size(vec2(300.0, 400.0))
        .build_ui_state(page, state);
    harness.run_steps(3);
    harness
}

fn many() -> Harness<'static, State> {
    let names: Vec<String> = (0..12).map(|at| format!("branch-{at}")).collect();
    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    names.push("origin/main");
    harness(&names)
}

fn press(harness: &mut Harness<'_, State>, key: Key) {
    harness.key_press(key);
    harness.run_steps(4);
}

fn click_at(harness: &mut Harness<'_, State>, pos: egui::Pos2) {
    harness.hover_at(pos);
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
}

/// The option that is highlighted, which has the focus for a screen reader.
fn lit(harness: &Harness<'_, State>) -> Option<String> {
    let mut options = harness.query_all_by_role(Kind::ListBoxOption);
    let lit = options.find(|node| node.accesskit_node().is_focused())?;
    lit.accesskit_node().label()
}

fn focus(harness: &Harness<'_, State>) -> Id {
    let focus = harness.ctx.memory(egui::Memory::focused);
    focus.expect("something has the focus")
}

fn is_open(harness: &Harness<'_, State>) -> bool {
    harness.query_by_role(Kind::ListBox).is_some()
}

fn rects(harness: &Harness<'_, State>, fits: impl Fn(&RectShape) -> bool) -> Vec<Rect> {
    let shapes = harness.output().shapes.iter();
    let rects = shapes.filter_map(|shape| match &shape.shape {
        Shape::Rect(rect) if fits(rect) => Some(rect.rect),
        _ => None,
    });
    rects.collect()
}

#[test]
fn a_screen_reader_gets_the_field_the_list_and_its_options() {
    let mut harness = harness(&FEW);
    let field = harness.get_by_role_and_label(Kind::ComboBox, "Remote branch");
    let node = field.accesskit_node();
    assert_eq!(node.value().as_deref(), Some("origin/main"));
    assert_eq!(node.data().is_expanded(), Some(false));
    assert!(!is_open(&harness));

    harness.get_by_label("Remote branch").click();
    harness.run_steps(4);
    let field = harness.get_by_role_and_label(Kind::ComboBox, "Remote branch");
    assert_eq!(field.accesskit_node().data().is_expanded(), Some(true));
    let list = harness.get_by_role_and_label(Kind::ListBox, "Remote branch");
    assert_eq!(list.accesskit_node().data().size_of_set(), Some(5));
    for (place, name) in FEW.into_iter().enumerate() {
        let option = harness.get_by_role_and_label(Kind::ListBoxOption, name);
        let node = option.accesskit_node();
        assert_eq!(node.data().position_in_set(), Some(place), "{name}");
        assert_eq!(node.is_selected(), Some(name == "origin/main"), "{name}");
        assert_eq!(node.is_disabled(), name == "release", "{name}");
    }
    assert_eq!(lit(&harness).as_deref(), Some("origin/main"));
}

#[test]
fn arrows_highlight_enter_chooses_and_escape_keeps_the_value() {
    let mut harness = harness(&FEW);
    press(&mut harness, Key::Tab);
    let field = focus(&harness);
    press(&mut harness, Key::ArrowDown);
    assert!(is_open(&harness));
    press(&mut harness, Key::ArrowDown);
    assert_eq!(lit(&harness).as_deref(), Some("feature/buttons"));
    assert_eq!(harness.state().value, "origin/main");
    press(&mut harness, Key::Escape);
    assert!(!is_open(&harness));
    assert_eq!(harness.state().value, "origin/main");
    assert_eq!(focus(&harness), field);

    // The last option cannot be used, so End stops before it.
    press(&mut harness, Key::Enter);
    press(&mut harness, Key::End);
    assert_eq!(lit(&harness).as_deref(), Some("feature/tabs"));
    press(&mut harness, Key::ArrowDown);
    assert_eq!(lit(&harness).as_deref(), Some("feature/tabs"));
    press(&mut harness, Key::Enter);
    assert_eq!(harness.state().value, "feature/tabs");
    assert!(!is_open(&harness));
    assert_eq!(focus(&harness), field);
}

#[test]
fn letters_jump_to_an_option() {
    let mut harness = harness(&FEW);
    press(&mut harness, Key::Tab);
    press(&mut harness, Key::Space);
    let letter = |harness: &mut Harness<'_, State>, text: &str| {
        harness.event(Event::Text(text.into()));
        harness.run_steps(3);
        lit(harness)
    };
    assert_eq!(letter(&mut harness, "m").as_deref(), Some("main"));
    harness.run_steps(8);
    assert_eq!(
        letter(&mut harness, "f").as_deref(),
        Some("feature/buttons")
    );
    harness.run_steps(8);
    assert_eq!(letter(&mut harness, "f").as_deref(), Some("feature/tabs"));
    harness.run_steps(8);
    assert_eq!(letter(&mut harness, "x").as_deref(), Some("feature/tabs"));
}

#[test]
fn a_long_list_has_a_search_with_the_focus() {
    let mut harness = many();
    press(&mut harness, Key::Tab);
    let field = focus(&harness);
    press(&mut harness, Key::ArrowDown);
    let search = focus(&harness);
    assert_ne!(search, field);
    assert_eq!(lit(&harness).as_deref(), Some("origin/main"));
    harness.event(Event::Text("branch-1".into()));
    harness.run_steps(4);
    let options = harness.get_all_by_role(Kind::ListBoxOption).count();
    assert_eq!(options, 3);
    assert_eq!(lit(&harness).as_deref(), Some("branch-1"));
    press(&mut harness, Key::ArrowDown);
    press(&mut harness, Key::Enter);
    assert_eq!(harness.state().value, "branch-10");
    assert_eq!(focus(&harness), field);

    press(&mut harness, Key::ArrowDown);
    harness.event(Event::Text("nothing".into()));
    harness.run_steps(4);
    assert!(harness.query_by_label("Nothing found").is_some());
    press(&mut harness, Key::Enter);
    press(&mut harness, Key::Escape);
    assert_eq!(harness.state().value, "branch-10");
    assert_eq!(focus(&harness), field);
}

#[test]
fn tab_closes_the_list_and_goes_on() {
    for mut harness in [harness(&FEW), many()] {
        press(&mut harness, Key::Tab);
        press(&mut harness, Key::ArrowDown);
        assert!(is_open(&harness));
        press(&mut harness, Key::Tab);
        assert!(!is_open(&harness));
        assert_eq!(focus(&harness), Id::unique("after"));
        assert_eq!(harness.state().value, "origin/main");
    }
}

#[test]
fn the_pointer_opens_chooses_and_closes() {
    let mut harness = harness(&FEW);
    harness.get_by_label("Remote branch").click();
    harness.run_steps(4);
    harness
        .get_by_role_and_label(Kind::ListBoxOption, "release")
        .click();
    harness.run_steps(4);
    assert!(is_open(&harness), "it cannot be chosen");
    harness
        .get_by_role_and_label(Kind::ListBoxOption, "main")
        .click();
    harness.run_steps(4);
    assert!(!is_open(&harness));
    assert_eq!(harness.state().value, "main");
    let field = harness.get_by_role_and_label(Kind::ComboBox, "Remote branch");
    let center = field.rect().center();
    for open in [true, false, true] {
        click_at(&mut harness, center);
        harness.run_steps(4);
        assert_eq!(is_open(&harness), open);
    }
    click_at(&mut harness, pos2(280.0, 390.0));
    harness.run_steps(4);
    assert!(!is_open(&harness));
}

#[test]
fn it_has_the_measures_of_the_design() {
    let mut harness = harness(&FEW);
    let colors = &theme::PALETTES[0];
    let line = |color| move |rect: &RectShape| rect.stroke == Stroke::new(1.0_f32, color);
    let field = harness.get_by_label("Remote branch").rect();
    assert_eq!(field.size(), vec2(216.0, 32.0));
    assert!(rects(&harness, line(colors.line)).contains(&field));

    harness.get_by_label("Remote branch").click();
    harness.run_steps(6);
    let option = |harness: &Harness<'_, State>, name| {
        harness
            .get_by_role_and_label(Kind::ListBoxOption, name)
            .rect()
    };
    let first = option(&harness, "main");
    assert_eq!(first.size(), vec2(208.0, 26.0));
    let second = option(&harness, "origin/main");
    assert!((second.top() - first.bottom()).abs() < 0.1);
    assert_eq!(rects(&harness, |rect| rect.fill == colors.active), [second]);
    assert_eq!(rects(&harness, line(colors.accent)), [second]);
    let ring = Stroke::new(control::RING, colors.accent);
    assert_eq!(
        rects(&harness, |rect| rect.stroke == ring),
        [field.expand(1.0)]
    );
    let gap = first.top() - field.bottom();
    assert!((gap - 8.0).abs() < 1.5, "{gap}");
}

#[test]
fn a_value_that_is_no_option_shows_the_hint() {
    let mut harness = harness(&FEW);
    harness.state_mut().value.clear();
    harness.state_mut().invalid = true;
    harness.run_steps(3);
    let field = harness.get_by_role_and_label(Kind::ComboBox, "Remote branch");
    let node = field.accesskit_node();
    assert_eq!(node.value(), None);
    assert_eq!(node.data().placeholder(), Some("Choose a branch"));
    assert_eq!(node.data().invalid(), Some(egui::accesskit::Invalid::True));
    let error = Stroke::new(1.0_f32, theme::PALETTES[0].error);
    assert_eq!(rects(&harness, |rect| rect.stroke == error).len(), 1);
    press(&mut harness, Key::Tab);
    press(&mut harness, Key::ArrowDown);
    press(&mut harness, Key::ArrowUp);
    press(&mut harness, Key::Enter);
    assert_eq!(harness.state().value, "feature/tabs");
}

#[test]
fn options_that_come_later_are_all_seen() {
    let mut harness = harness(&["main"]);
    harness.get_by_label("Remote branch").click();
    harness.run_steps(6);
    harness.state_mut().options = FEW.map(str::to_owned).to_vec();
    harness.run_steps(6);
    let list = harness.get_by_role(Kind::ListBox).rect();
    let last = harness.get_by_role_and_label(Kind::ListBoxOption, "release");
    assert!(list.height() >= 5.0 * 26.0, "{list}");
    let last = last.rect();
    let seen = harness
        .output()
        .shapes
        .iter()
        .any(|shape| match &shape.shape {
            Shape::Text(text) => {
                let release = text.galley.text() == "release";
                release && shape.clip_rect.contains_rect(last.shrink(4.0))
            }
            _ => false,
        });
    assert!(seen, "the last option is cut off");
    assert_eq!(harness.state().value, "origin/main");
}
