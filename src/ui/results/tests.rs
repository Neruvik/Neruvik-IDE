use super::*;
use crate::testing::{Case, Page, Set};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

struct Shows {
    view: ResultsView,
    list: List,
    facts: Facts,
    acts: Vec<Act>,
    page: Option<Page>,
}

fn case(id: &str, status: Status, output: &str) -> Case {
    Case {
        id: id.to_owned(),
        status,
        output: output.to_owned(),
        ..Case::default()
    }
}

fn set(label: &str, status: Status) -> Set {
    Set {
        label: label.to_owned(),
        status,
        output: format!("about {label}"),
        time: None,
    }
}

fn list() -> List {
    let mut sums = case(r"App\CalcTest::testSums", Status::Failed, "");
    sums.sets = vec![set("small", Status::Passed), set("big", Status::Failed)];
    List::new(vec![
        case(r"App\CalcTest::testAdds", Status::Passed, "says hello"),
        sums,
        case(r"App\LoginTest::testLogin", Status::Failed, "no session"),
    ])
}

fn show(list: List, size: egui::Vec2) -> Harness<'static, Shows> {
    let state = Shows {
        view: ResultsView::default(),
        list,
        facts: Facts {
            runner: Runner::Phpunit,
            busy: false,
            running: false,
            stopping: false,
            place: "Local".into(),
        },
        acts: Vec::new(),
        page: None,
    };
    let app = |ui: &mut Ui, state: &mut Shows| {
        let bar = state
            .view
            .bar(ui, &state.list, &state.facts, state.page.as_mut());
        let body = state.view.body(ui, &state.list, None, &state.facts);
        state.acts.extend(bar.into_iter().chain(body));
    };
    let mut harness = Harness::builder()
        .with_size(size)
        .build_ui_state(app, state);
    harness.run_steps(3);
    harness
}

const WHOLE: egui::Vec2 = vec2(1100.0, 500.0);

fn chosen(harness: &Harness<'_, Shows>) -> Option<Key> {
    match &harness.state().view.chosen {
        Some(Chosen::Test(key)) => Some(key.clone()),
        _ => None,
    }
}

fn is_chosen(harness: &Harness<'_, Shows>, id: &str, set: Option<&str>) {
    let key = (id.to_owned(), set.map(str::to_owned));
    assert_eq!(chosen(harness), Some(key));
}

#[test]
fn the_first_failure_is_chosen_until_the_person_chooses() {
    let mut harness = show(list(), WHOLE);
    is_chosen(&harness, r"App\CalcTest::testSums", Some("big"));
    assert!(harness.query_by_label("about big").is_some());

    // An earlier failure takes its place only while the person chose nothing.
    let earlier = |harness: &mut Harness<'_, Shows>, status| {
        harness.state_mut().list.cases[0].status = status;
        harness.state_mut().list.changes += 1;
        harness.run_steps(3);
    };
    harness
        .get_by_role_and_label(Role::TreeItem, "testLogin: failed")
        .click();
    harness.run_steps(3);
    earlier(&mut harness, Status::Failed);
    is_chosen(&harness, r"App\LoginTest::testLogin", None);
}

#[test]
fn the_buttons_go_from_failure_to_failure_and_around() {
    let mut harness = show(list(), WHOLE);
    let next = |harness: &mut Harness<'_, Shows>, name: &str| {
        harness.get_by_label(name).click();
        harness.run_steps(3);
    };
    next(&mut harness, "Next failure");
    is_chosen(&harness, r"App\LoginTest::testLogin", None);
    next(&mut harness, "Next failure");
    is_chosen(&harness, r"App\CalcTest::testSums", Some("big"));
    next(&mut harness, "Previous failure");
    is_chosen(&harness, r"App\LoginTest::testLogin", None);
}

#[test]
fn the_arrows_move_in_the_tree_and_enter_opens_a_test() {
    let mut harness = show(list(), WHOLE);
    harness
        .get_by_role_and_label(Role::TreeItem, "testAdds: passed")
        .click();
    harness.run_steps(3);
    let mut press = |key| {
        harness.key_press(key);
        harness.run_steps(3);
    };
    // Past the open test to its first data set, back to the test, and closed.
    press(Press::ArrowDown);
    press(Press::ArrowDown);
    press(Press::ArrowLeft);
    press(Press::ArrowLeft);
    press(Press::Enter);
    is_chosen(&harness, r"App\CalcTest::testSums", None);
    let set = harness.query_by_role_and_label(Role::TreeItem, "big: failed");
    assert!(set.is_none());
    let opened = Act::Open(r"App\CalcTest::testSums".into());
    assert_eq!(harness.state().acts, [opened]);
    // Screen readers are told where the keys are.
    let tree = harness.get_by_role(Role::Tree);
    assert_eq!(
        tree.accesskit_node().value().as_deref(),
        Some("testSums: failed")
    );
}

#[test]
fn the_buttons_run_all_the_failed_and_the_chosen_tests() {
    let mut harness = show(list(), WHOLE);
    for name in ["Run all", "Run failed (2)", "Run this test"] {
        harness.get_by_label(name).click();
        harness.run_steps(3);
    }
    let acts = &harness.state().acts;
    assert_eq!(acts[..2], [Act::RunAll, Act::RunFailed]);
    let Act::Run(picks) = &acts[2] else {
        panic!("{acts:?}");
    };
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].set.as_deref(), Some("big"));
    // Nothing can be started twice.
    harness.state_mut().facts.busy = true;
    harness.run_steps(3);
    let all = harness.get_by_label("Run all");
    assert!(all.accesskit_node().is_disabled());
}

#[test]
fn a_filter_hides_results_and_says_so() {
    let mut harness = show(list(), WHOLE);
    harness.get_by_label("Show failed: 2").click();
    harness.run_steps(3);
    let row = |name| harness.query_by_role_and_label(Role::TreeItem, name);
    assert!(row("testLogin: failed").is_none());
    assert!(row("testAdds: passed").is_some());
}

#[test]
fn the_details_are_below_the_tree_in_a_narrow_panel() {
    let place = |size| {
        let harness = show(list(), size);
        let row = harness.get_by_role_and_label(Role::TreeItem, "testAdds: passed");
        (row.rect(), harness.get_by_label("about big").rect())
    };
    let (row, details) = place(WHOLE);
    assert!(details.left() > row.right());
    let (row, details) = place(vec2(400.0, 600.0));
    assert!(details.top() > row.bottom() && details.left() < row.right());
    // Below each other there would be room for neither.
    let (row, details) = place(vec2(600.0, 180.0));
    assert!(details.left() > row.right());
}

#[test]
fn the_buttons_have_room_in_a_panel_at_the_side() {
    let mut harness = show(list(), vec2(345.0, 600.0));
    harness.state_mut().page = Some(Page::Tests);
    harness.run_steps(3);
    let groups = harness.get_by_label("Group by").rect();
    let pages = harness.get_by_label("Tests page").rect();
    assert!(groups.right() <= pages.left(), "{groups:?} {pages:?}");
}

#[test]
fn a_stopped_run_does_not_say_that_all_tests_passed() {
    let passed = || List::new(vec![case(r"App\CalcTest::testAdds", Status::Passed, "")]);
    let harness = show(passed(), WHOLE);
    assert!(harness.query_by_label("All tests passed").is_some());

    let mut list = passed();
    list.stopped = true;
    let harness = show(list, WHOLE);
    assert!(harness.query_by_label("All tests passed").is_none());
    assert!(harness.query_by_label("The tests were stopped").is_some());

    let mut list = passed();
    list.stopped = true;
    list.missing = 3;
    let mut harness = show(list, WHOLE);
    assert!(harness.query_by_label("3 tests did not run").is_some());
    harness.get_by_label("Run again").click();
    harness.run_steps(3);
    assert_eq!(harness.state().acts, [Act::RunAll]);
}

#[test]
fn a_failure_without_a_reason_is_said_to_have_none() {
    let id = r"App\CalcTest::testAdds";
    let harness = show(List::new(vec![case(id, Status::Failed, "")]), WHOLE);
    let text = "The program ended before it said why this test failed.";
    assert!(harness.query_by_label(text).is_some());
}

#[test]
fn of_ten_thousand_tests_only_those_in_view_are_drawn() {
    let cases = (0..10_000).map(|at| {
        let id = format!(r"App\Class{}Test::test{at}", at / 20);
        let failed = at == 9_990;
        let status = if failed {
            Status::Failed
        } else {
            Status::Passed
        };
        case(&id, status, "")
    });
    let mut harness = show(List::new(cases.collect()), WHOLE);
    // The failure is far down and in view.
    let row = harness.get_by_role_and_label(Role::TreeItem, "test9990: failed");
    assert!(row.rect().bottom() <= WHOLE.y);
    assert!(harness.query_all_by_role(Role::TreeItem).count() < 40);
    // Frames without new results do not lay the rows out again.
    let laid = harness.state().view.laid.at;
    let start = Instant::now();
    harness.run_steps(20);
    assert_eq!(harness.state().view.laid.at, laid);
    assert!(start.elapsed() < Duration::from_secs(5));
}
