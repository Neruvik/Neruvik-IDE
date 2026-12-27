use super::*;
use crate::testing::{Set, Title};

fn case(id: &str, status: Status) -> Case {
    Case {
        id: id.to_owned(),
        status,
        ..Case::default()
    }
}

fn set(label: &str, status: Status) -> Set {
    Set {
        label: label.to_owned(),
        status,
        output: String::new(),
        time: None,
    }
}

fn of_suite(suite: &str, group: &str, name: &str) -> Case {
    Case {
        id: format!("{suite}::{group}::{name}"),
        status: Status::Passed,
        title: Some(Title {
            suite: suite.to_owned(),
            group: group.to_owned(),
            name: name.to_owned(),
        }),
        ..Case::default()
    }
}

/// The shown rows as text, with their depth as spaces and `+` for what is closed.
fn rows(shown: &Shown, tree: &Tree, list: &List) -> Vec<String> {
    let text = |row: &Row| {
        let label = match row.item {
            Item::Group(at) => tree.nodes[at].label.clone(),
            Item::Test(at, None) => list.cases[at].name().to_owned(),
            Item::Test(at, Some(set)) => list.cases[at].sets[set].label.clone(),
        };
        let closed = if row.open == Some(false) { "+" } else { "" };
        format!("{}{closed}{label}", "  ".repeat(row.depth.into()))
    };
    shown.rows(tree, &list.cases).iter().map(text).collect()
}

fn structure(list: &List, runner: Runner) -> Tree {
    Tree::new(list, runner, Grouping::Structure, None)
}

fn php() -> List {
    let mut sums = case(r"App\Tests\Unit\CalcTest::testSums", Status::Failed);
    sums.sets = vec![
        set("small", Status::Passed),
        set("big", Status::Failed),
        set("odd", Status::Errored),
    ];
    List::new(vec![
        case(r"App\Tests\Unit\CalcTest::testAdds", Status::Passed),
        sums,
        case(r"App\Tests\Web\LoginTest::testLogin", Status::Passed),
        case(r"App\Tests\Web\LoginTest::testLogout", Status::Skipped),
    ])
}

#[test]
fn classes_are_below_their_namespace_without_what_all_share() {
    let list = php();
    let tree = structure(&list, Runner::Phpunit);
    let shown = rows(&Shown::default(), &tree, &list);
    // What has no failure is closed when something failed.
    assert_eq!(
        shown,
        [
            "Unit",
            "  CalcTest",
            "    testAdds",
            "    testSums",
            "      small",
            "      big",
            "      odd",
            "+Web",
        ]
    );
    // Data sets count, and not the test that has them.
    let counts = tree.counts;
    assert_eq!((counts.passed, counts.failed), (3, 2));
    assert_eq!((counts.errored, counts.skipped), (1, 1));
    assert_eq!(tree.nodes[0].counts.failed, 2);
    assert_eq!(tree.nodes[0].counts.status(), Status::Failed);
}

#[test]
fn modules_are_below_their_target_and_equal_names_stay_apart() {
    let lib = of_suite("src/lib.rs (shop)", "cart::tests", "adds");
    let bin = of_suite("src/main.rs (shop)", "cart::tests", "adds");
    let list = List::new(vec![lib, bin]);
    let tree = structure(&list, Runner::Cargo);
    let shown = rows(&Shown::default(), &tree, &list);
    let expected = [
        "shop · lib",
        "  cart",
        "    adds",
        "shop · bin",
        "  cart",
        "    adds",
    ];
    assert_eq!(shown, expected);
    assert_eq!(tree.nodes[0].suite.as_deref(), Some("src/lib.rs (shop)"));
    assert_eq!(tree.cases(0), [0]);
}

#[test]
fn directories_come_from_the_files_of_the_tests() {
    let mut list = php();
    for case in &mut list.cases {
        let class = case.group().rsplit('\\').next().unwrap().to_owned();
        case.file = Some(format!("tests/{class}.php"));
    }
    let tree = Tree::new(&list, Runner::Phpunit, Grouping::Directory, None);
    let shown = rows(&Shown::default(), &tree, &list);
    assert_eq!(shown[..3], ["tests", "  CalcTest.php", "    testAdds"]);
    assert_eq!(shown.last().unwrap(), "  +LoginTest.php");
}

#[test]
fn filters_and_the_search_leave_out_groups_without_a_match() {
    let list = php();
    let tree = structure(&list, Runner::Phpunit);
    let mut shown = Shown::default();
    shown.hides.passed = true;
    shown.hides.skipped = true;
    let failed = [
        "Unit",
        "  CalcTest",
        "    testSums",
        "      big",
        "      odd",
    ];
    assert_eq!(rows(&shown, &tree, &list), failed);

    let mut shown = Shown {
        search: "login".into(),
        ..Shown::default()
    };
    // The class is found too, and a search opens what it finds.
    let found = ["Web", "  LoginTest", "    testLogin", "    testLogout"];
    assert_eq!(rows(&shown, &tree, &list), found);
    shown.search = "odd".into();
    let found = ["Unit", "  CalcTest", "    testSums", "      odd"];
    assert_eq!(rows(&shown, &tree, &list), found);
    shown.search = "nothing".into();
    assert_eq!(rows(&shown, &tree, &list), [""; 0]);
}

#[test]
fn the_choice_of_the_person_to_open_a_group_outlives_new_results() {
    let mut list = php();
    let tree = structure(&list, Runner::Phpunit);
    let mut shown = Shown::default();
    shown.folds.insert(tree.nodes[0].key.clone(), false);
    assert_eq!(rows(&shown, &tree, &list), ["+Unit", "+Web"]);
    list.cases[2].status = Status::Failed;
    let tree = structure(&list, Runner::Phpunit);
    let expected = [
        "+Unit",
        "Web",
        "  LoginTest",
        "    testLogin",
        "    testLogout",
    ];
    assert_eq!(rows(&shown, &tree, &list), expected);
}

#[test]
fn failures_are_the_failed_data_sets_with_the_groups_above_them() {
    let list = php();
    let tree = structure(&list, Runner::Phpunit);
    let failures = Shown::failures(&tree, &list.cases);
    let id = list.cases[1].id.clone();
    let keys: Vec<_> = failures.iter().map(|(key, _)| key.clone()).collect();
    assert_eq!(
        keys,
        [
            (id.clone(), Some("big".into())),
            (id.clone(), Some("odd".into()))
        ]
    );
    assert_eq!(failures[0].1.last(), Some(&id));
}

#[test]
fn a_group_has_a_time_only_when_all_of_its_tests_have_one() {
    let mut list = php();
    let time = Duration::from_millis(20);
    list.cases[0].time = Some(time);
    list.cases[2].time = Some(time);
    let tree = structure(&list, Runner::Phpunit);
    let of = |label: &str| {
        let node = tree.nodes.iter().find(|node| node.label == label);
        node.unwrap().time
    };
    assert_eq!(of("CalcTest"), None);
    // The skipped test took none.
    assert_eq!(of("Web"), Some(time));

    let mut list = List::new(vec![of_suite("src/lib.rs (shop)", "", "adds")]);
    list.times.insert("src/lib.rs (shop)".into(), time);
    assert_eq!(structure(&list, Runner::Cargo).nodes[0].time, Some(time));
}
