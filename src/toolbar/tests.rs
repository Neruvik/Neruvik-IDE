use super::*;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

struct Page {
    room: f32,
    rare: bool,
    picked: Option<u8>,
}

fn harness(room: f32, rare: bool) -> Harness<'static, Page> {
    let page = |ui: &mut Ui, page: &mut Page| {
        crate::theme::apply(ui.ctx(), "material");
        let mut bar = Toolbar::new("File")
            .action(Action::new(0, "File history", "The commits of the file"))
            .action(Action::new(1, "Blame", "").toggle(true))
            .action(Action::new(2, "Trace", "").enabled(false));
        if page.rare {
            bar = bar.action(Action::new(3, "To agent", "").rare());
        }
        let area = Rect::from_min_size(pos2(8.0, 8.0), vec2(page.room, 40.0));
        let (picked, left) = bar.show_at_end(ui, area);
        assert!(left >= area.left() || page.room < control::TOOLBAR);
        page.picked = page.picked.or(picked);
    };
    let page_state = Page {
        room,
        rare,
        picked: None,
    };
    let mut harness = Harness::new_ui_state(page, page_state);
    harness.run_steps(3);
    harness
}

const ALL: [&str; 3] = ["File history", "Blame", "Trace"];

fn shown(harness: &Harness<'_, Page>) -> Vec<&'static str> {
    let shown = |name: &&str| harness.query_by_label(name).is_some();
    ALL.into_iter().filter(shown).collect()
}

#[test]
fn with_room_for_all_there_is_no_menu() {
    let page = harness(600.0, false);
    assert_eq!(shown(&page), ALL);
    assert!(page.query_by_label("More actions").is_none());
    let blame = page.get_by_label("Blame").rect();
    assert!(page.get_by_label("Trace").rect().right() <= 608.0);
    assert!(blame.left() > page.get_by_label("File history").rect().right());
}

#[test]
fn actions_go_into_the_menu_from_the_right_and_keep_their_order() {
    let mut last = ALL.len() + 1;
    for room in [600.0, 220.0, 160.0, 60.0] {
        let page = harness(room, true);
        let shown = shown(&page);
        assert_eq!(shown, ALL[..shown.len()], "{room}");
        assert!(shown.len() < last, "{room}: {shown:?}");
        assert!(page.get_by_label("More actions").rect().right() <= room + 8.1);
        last = shown.len();
    }
    assert_eq!(last, 0);
    let mut page = harness(60.0, true);
    page.get_by_label("More actions").click();
    page.run_steps(4);
    assert_eq!(shown(&page), ALL);
    assert!(page.get_by_label("Trace").accesskit_node().is_disabled());
    let top = |name| page.get_by_label(name).rect().top();
    assert!(top("Blame") < top("Trace") && top("Trace") < top("To agent"));
    page.get_by_label("Blame").click();
    page.run_steps(3);
    assert_eq!(page.state().picked, Some(1));
}
