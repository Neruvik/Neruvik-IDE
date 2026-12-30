use super::*;
use crate::theme;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const TITLE: &str = "Send with";

struct Page {
    count: usize,
    picked: Option<Picked>,
}

fn harness(count: usize) -> Harness<'static, Page> {
    let page = |ui: &mut Ui, page: &mut Page| {
        theme::apply(ui.ctx(), "material");
        dialog::give_keyboard_back(ui.ctx());
        if page.picked.is_some() {
            return;
        }
        let mut dialog = Choose::new("test-choose", TITLE).always("Do not ask again");
        for index in 0..page.count {
            dialog = dialog.option(format!("Option {index}"), "6 variables", "");
        }
        page.picked = dialog.show(ui.ctx());
    };
    let page_state = Page {
        count,
        picked: None,
    };
    let mut harness = Harness::builder()
        .with_size(vec2(700.0, 500.0))
        .build_ui_state(page, page_state);
    harness.run_steps(5);
    harness
}

fn press(harness: &mut Harness<'_, Page>, key: Key) {
    harness.key_press(key);
    harness.run_steps(3);
}

/// Whether the search has the keyboard. For a screen reader the highlighted option has it.
fn searches(harness: &Harness<'_, Page>) -> bool {
    let field = Id::unique("test-choose").with("search");
    harness.ctx.memory(|memory| memory.has_focus(field))
}

fn option(index: usize, always: bool) -> Picked {
    Picked::Option { index, always }
}

#[test]
fn enter_chooses_the_first_and_arrows_go_on() {
    let mut page = harness(3);
    press(&mut page, Key::Enter);
    assert_eq!(page.state().picked, Some(option(0, false)));
    let mut page = harness(3);
    for key in [Key::ArrowDown, Key::ArrowDown, Key::ArrowDown, Key::ArrowUp] {
        press(&mut page, key);
    }
    press(&mut page, Key::Enter);
    assert_eq!(page.state().picked, Some(option(1, false)));
}

#[test]
fn a_click_chooses_with_the_box_and_escape_cancels() {
    let mut page = harness(3);
    page.get_by_label("Do not ask again").click();
    page.run_steps(3);
    assert_eq!(page.state().picked, None);
    press(&mut page, Key::ArrowDown);
    press(&mut page, Key::Enter);
    assert_eq!(page.state().picked, Some(option(1, true)));
    let mut page = harness(3);
    page.get_by_label("Do not ask again").click();
    page.run_steps(3);
    page.get_by_label("Option 2").click();
    page.run_steps(3);
    assert_eq!(page.state().picked, Some(option(2, true)));
    let mut page = harness(3);
    press(&mut page, Key::Escape);
    assert_eq!(page.state().picked, Some(Picked::Cancel));
}

#[test]
fn many_options_have_a_search_and_the_arrows_work_in_it() {
    assert!(harness(MANY - 1).query_by_label("Filter").is_none());
    let mut page = harness(12);
    assert!(searches(&page));
    page.get_by_label("Filter").type_text("option 1");
    page.run_steps(3);
    assert!(page.query_by_label("Option 0").is_none());
    press(&mut page, Key::ArrowDown);
    press(&mut page, Key::Enter);
    assert_eq!(page.state().picked, Some(option(10, false)));
}

#[test]
fn a_search_without_a_match_can_be_cleared() {
    let mut page = harness(12);
    page.get_by_label("Filter").type_text("prod");
    page.run_steps(3);
    assert!(page.query_by_label("Option 0").is_none());
    press(&mut page, Key::Enter);
    assert_eq!(page.state().picked, None, "there is nothing to choose");
    page.get_by_label("Clear search").click();
    page.run_steps(4);
    assert!(page.query_by_label("Option 0").is_some());
    assert!(searches(&page));
}

#[test]
fn a_screen_reader_hears_the_highlighted_option() {
    let page = harness(3);
    let first = page.get_by_label("Option 0").accesskit_node();
    assert_eq!(first.role(), Kind::ListBoxOption);
    assert_eq!(first.is_selected(), Some(true));
    assert_eq!(first.data().description(), Some("6 variables"));
    let second = page.get_by_label("Option 1").accesskit_node();
    assert_eq!(second.is_selected(), Some(false));
}
