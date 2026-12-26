use super::explorer::List;
use super::runner::Spot;
use super::*;
use std::path::Path;

fn case(id: &str, status: Status) -> Case {
    Case {
        id: id.into(),
        status,
        ..Case::default()
    }
}

fn spots(path: &str, text: &str) -> Vec<(usize, String)> {
    let path = Path::new(path);
    let runner = Runner::of_file(path).next().expect("a runner");
    let spots = runner.kit().spots(path, text).into_iter();
    spots.map(|Spot { line, name, .. }| (line, name)).collect()
}

#[test]
fn test_functions_are_found_for_the_gutter() {
    let rust = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {}\n    fn helper() {}\n    #[tokio::test]\n    async fn waits() {}\n}\n";
    assert_eq!(
        spots("src/calc.rs", rust),
        [(3, "adds".to_owned()), (6, "waits".to_owned())]
    );
    let python = "def helper():\n    pass\ndef test_add():\n    pass\n";
    assert_eq!(spots("t.py", python), [(2, "test_add".to_owned())]);
    let go = "func TestAdd(t *testing.T) {}\nfunc add() {}\n";
    assert_eq!(spots("a_test.go", go), [(0, "TestAdd".to_owned())]);
}

#[test]
fn statuses_prefer_the_test_in_the_same_file() {
    let explorer = Explorer::with(
        Runner::Cargo,
        vec![
            case("other::tests::adds", Status::Failed),
            case("calc::tests::adds", Status::Passed),
        ],
    );
    assert_eq!(
        explorer.status_of(Path::new("src/calc.rs"), "adds"),
        Some(Status::Passed)
    );
    assert_eq!(explorer.status_of(Path::new("src/x.rs"), "nope"), None);
}

#[test]
fn a_project_can_have_several_runners() -> std::io::Result<()> {
    let temp = tempfile::tempdir()?;
    assert_eq!(Runner::detect(temp.path()), []);
    for file in ["phpunit.xml.dist", "Cargo.toml", "pytest.ini", "go.mod"] {
        std::fs::write(temp.path().join(file), "")?;
    }
    let all = Runner::detect(temp.path());
    assert_eq!(
        all,
        [Runner::Cargo, Runner::Go, Runner::Pytest, Runner::Phpunit]
    );
    for runner in all {
        assert_eq!(Runner::named(runner.name()), Some(runner));
    }
    Ok(())
}

fn set(id: &str, label: &str, status: Status) -> Found {
    Found {
        set: Some(label.into()),
        ..Found::new(id, status)
    }
}

/// A list with a method with three data sets, another method and another class.
fn list() -> List {
    let mut list = List::default();
    list.relist(vec![
        Found::new("A::one", Status::Unknown),
        set("A::two", "#0", Status::Unknown),
        set("A::two", "#1", Status::Unknown),
        set("A::two", "\"x\"", Status::Unknown),
        Found::new("B::one", Status::Unknown),
    ]);
    list
}

fn statuses(list: &List) -> Vec<Status> {
    list.cases.iter().map(|case| case.status).collect()
}

#[test]
fn data_sets_belong_to_their_method() {
    let mut list = list();
    assert_eq!(list.cases.len(), 3);
    list.start(&[]);
    assert_eq!(statuses(&list), [Status::Running; 3]);
    list.take(vec![set("A::two", "#0", Status::Passed)]);
    assert_eq!(list.cases[1].status, Status::Running);
    list.take(vec![
        set("A::two", "#1", Status::Failed),
        set("A::two", "\"x\"", Status::Passed),
        Found::new("A::one", Status::Passed),
        Found::new("B::one", Status::Errored),
    ]);
    assert_eq!(
        statuses(&list),
        [Status::Passed, Status::Failed, Status::Errored]
    );
    let failed: Vec<_> = list
        .failed()
        .into_iter()
        .map(|it| (it.id, it.set))
        .collect();
    let sets = [
        ("A::two".to_owned(), Some("#1".to_owned())),
        ("B::one".to_owned(), None),
    ];
    assert_eq!(failed, sets);
    // The failed set alone runs, and then the method has passed.
    list.start(&list.failed());
    assert_eq!(list.cases[1].sets[0].status, Status::Passed);
    list.take(vec![set("A::two", "#1", Status::Passed)]);
    assert_eq!(list.cases[1].status, Status::Passed);
    assert_eq!(list.finish(true), 1, "B::one told nothing");
    assert_eq!(
        statuses(&list),
        [Status::Passed, Status::Passed, Status::Unknown]
    );
}

#[test]
fn a_test_outside_of_any_module_has_its_result() {
    let mut list = List::default();
    list.relist(vec![Found::new("it_works", Status::Unknown)]);
    list.start(&[]);
    list.take(vec![Found::new("it_works", Status::Passed)]);
    assert_eq!(list.finish(true), 0);
    assert_eq!(statuses(&list), [Status::Passed]);
}

#[test]
fn a_whole_run_forgets_data_sets_that_are_gone() {
    let mut list = list();
    list.start(&[Pick::whole("A::two")]);
    list.take(vec![set("A::two", "\"y\"", Status::Passed)]);
    assert_eq!(list.finish(true), 0);
    let labels: Vec<_> = list.cases[1]
        .sets
        .iter()
        .map(|it| it.label.as_str())
        .collect();
    assert_eq!(labels, ["\"y\""]);
    assert_eq!(list.cases[1].status, Status::Passed);
    // One that ended early says nothing about them.
    list.start(&[]);
    assert_eq!(list.finish(false), 3);
    assert_eq!(list.cases[1].sets.len(), 1);
    assert_eq!(statuses(&list), [Status::Unknown; 3]);
}

#[test]
fn a_class_that_cannot_be_prepared_fails_all_its_tests() {
    let mut list = list();
    list.start(&[]);
    list.take(vec![Found {
        group: true,
        output: "no database".into(),
        ..Found::new("A", Status::Errored)
    }]);
    list.finish(false);
    assert_eq!(
        statuses(&list),
        [Status::Errored, Status::Errored, Status::Unknown]
    );
    assert_eq!(list.cases[1].output, "no database");
}

#[test]
fn a_new_list_keeps_results_and_the_order_of_the_runner() {
    let mut list = list();
    list.take(vec![
        Found::new("B::one", Status::Passed),
        set("A::two", "#1", Status::Failed),
    ]);
    list.relist(vec![
        Found::new("B::one", Status::Unknown),
        set("A::two", "#1", Status::Unknown),
        Found::new("B::two", Status::Unknown),
    ]);
    let ids: Vec<_> = list.cases.iter().map(|case| case.id.as_str()).collect();
    assert_eq!(ids, ["B::one", "B::two", "A::two"]);
    assert_eq!(
        statuses(&list),
        [Status::Passed, Status::Unknown, Status::Failed]
    );
}

#[test]
fn the_choice_is_kept_with_the_session() {
    let choice = Choice {
        runner: Some("PHPUnit".into()),
        place: Some(Place::Target("docker1".into())),
    };
    let text = serde_json::to_string(&choice).expect("JSON");
    assert_eq!(text, r#"{"runner":"PHPUnit","place":{"target":"docker1"}}"#);
    assert_eq!(serde_json::from_str::<Choice>(&text).ok(), Some(choice));
    let empty: Choice = serde_json::from_str("{}").expect("a session from before");
    assert_eq!(empty, Choice::default());
}

mod in_the_app {
    use super::*;
    use crate::testing::open::Sought;
    use crate::{App, Context};
    use std::fs;
    use std::path::PathBuf;

    const CONFIG: &str = r#"{"run_configurations": [{"name": "Unit", "program": "php", "args": "vendor/bin/phpunit -v", "target": "t1"}],
        "run_targets": [{"id": "t1", "name": "app", "plugin": "nobody.knows", "kind": "x", "kind_name": "X", "paths": [{"project": ".", "target": "/srv/app"}]}]}"#;

    fn app(root: &Path, ctx: &Context) -> App {
        let mut app = App::new(ctx, None);
        app.recent_path = None;
        app.open_project(root, ctx);
        app
    }

    fn settle(app: &mut App, ctx: &Context) {
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.tests.busy() && std::time::Instant::now() < limit {
            app.poll_tests(ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!app.tests.busy());
    }

    fn project() -> std::io::Result<tempfile::TempDir> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join(".neruvik"))?;
        fs::write(temp.path().join(".neruvik/config.json"), CONFIG)?;
        fs::write(temp.path().join("phpunit.xml"), "<phpunit/>")?;
        fs::write(temp.path().join("go.mod"), "module x\n")?;
        Ok(temp)
    }

    #[test]
    fn the_choice_is_remembered_and_nothing_falls_back_to_this_computer() -> std::io::Result<()> {
        let temp = project()?;
        let ctx = Context::default();
        // No program here may be a real one.
        crate::workspace::set_tools_dir(Some(temp.path().into()));
        let mut first = app(temp.path(), &ctx);
        assert_eq!(first.test_place(Runner::Go), Place::Local);
        let place = Place::Target("t1".into());
        assert_eq!(
            first.test_place(Runner::Phpunit),
            place,
            "as its configuration"
        );
        first.tests.runners = Runner::detect(temp.path());
        first.choose_runner(Runner::Phpunit, &ctx);
        assert!(!first.tests.busy(), "nothing starts in a target unasked");
        first.run_tests(Vec::new(), &ctx);
        settle(&mut first, &ctx);
        let list = first.tests.list().expect("the list");
        let error = list.error.as_deref().expect("its plugin is missing");
        assert!(error.contains("app"), "{error}");
        assert_eq!(list.cases, []);

        first.choose_test_place(Place::Target("gone".into()), &ctx);
        let mut second = app(temp.path(), &ctx);
        assert_eq!(
            second.test_place(Runner::Phpunit),
            Place::Target("gone".into())
        );
        second.open_tests(&ctx);
        settle(&mut second, &ctx);
        assert_eq!(second.tests.runner, Some(Runner::Phpunit));
        assert!(second.tests.list().is_none_or(|list| list.error.is_none()));
        Ok(())
    }

    #[test]
    fn the_agent_hears_where_the_tests_run_and_sees_paths_of_the_project() -> std::io::Result<()> {
        let temp = project()?;
        let ctx = Context::default();
        let mut app = app(temp.path(), &ctx);
        let mut case = case("App\\CalcTest::testSums", Status::Failed);
        for (label, status) in [("#0", Status::Failed), ("#1", Status::Passed)] {
            case.sets.push(Set {
                label: label.into(),
                status,
                output: format!("output of {label}\n/srv/app/src/Calc.php:7"),
            });
        }
        app.tests = Explorer::with(Runner::Phpunit, vec![case]);
        app.tests.show_paths(
            &app.launcher(app.workspace.as_ref().expect("a project")),
            "t1",
            &ctx,
        );
        let (_, request) = app
            .fix_request("App\\CalcTest::testSums", None)
            .expect("a request");
        for text in [
            "run target `app`, not on this computer",
            "vendor/bin/phpunit --filter",
            "[#0]\noutput of #0\nsrc/Calc.php:7",
        ] {
            assert!(request.contains(text), "{text}: {request}");
        }
        assert!(!request.contains("output of #1"), "{request}");
        app.tests.choice.place = Some(Place::Local);
        let (_, request) = app
            .fix_request("App\\CalcTest::testSums", Some("#0"))
            .expect("a request");
        assert!(request.contains("with data set #0` fails"), "{request}");
        assert!(!request.contains("run target"), "{request}");
        Ok(())
    }

    #[test]
    fn a_test_is_found_where_it_is_written() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let files = [
            (
                "tests/A/CalcTest.php",
                "<?php namespace A;\nuse S\\Shared;\nclass CalcTest extends \\S\\Base { use Shared;\n function testOwn() {} }",
            ),
            (
                "tests/B/CalcTest.php",
                "<?php namespace B;\nclass CalcTest extends \\S\\Base {\n\n function testOwn() {} }",
            ),
            (
                "tests/S/Base.php",
                "<?php namespace S;\nabstract class Base extends Root {}",
            ),
            (
                "tests/S/Root.php",
                "<?php namespace S;\n\n\n\nabstract class Root extends Base { function testRoot() {} }",
            ),
            (
                "tests/S/Shared.php",
                "<?php namespace S;\n\ntrait Shared {\n\n\n function testShared() {} }",
            ),
        ];
        for (file, text) in files {
            let path = temp.path().join(file);
            fs::create_dir_all(path.parent().expect("a directory"))?;
            fs::write(path, text)?;
        }
        let find = |class: &str, name: &str, file: Option<&str>| {
            let sought = Sought {
                root: temp.path().into(),
                files: files.iter().map(|(file, _)| PathBuf::from(file)).collect(),
                runner: Runner::Phpunit,
                group: class.into(),
                name: name.into(),
                file: file.map(str::to_owned),
            };
            let (path, line) = sought.find()?;
            Some((path.to_string_lossy().replace('\\', "/"), line))
        };
        let at = |file: &str, line| Some((file.to_owned(), line));
        assert_eq!(
            find("B\\CalcTest", "testOwn", None),
            at("tests/B/CalcTest.php", 3)
        );
        assert_eq!(
            find("A\\CalcTest", "testShared", None),
            at("tests/S/Shared.php", 5)
        );
        assert_eq!(
            find("A\\CalcTest", "testRoot", None),
            at("tests/S/Root.php", 4)
        );
        assert_eq!(
            find("A\\CalcTest", "gone", None),
            at("tests/A/CalcTest.php", 2)
        );
        let told = Some("tests/A/CalcTest.php");
        assert_eq!(
            find("A\\CalcTest", "testOwn", told),
            at("tests/A/CalcTest.php", 3)
        );
        // What the runner told is only a hint: the class decides.
        assert_eq!(
            find("B\\CalcTest", "testOwn", told),
            at("tests/B/CalcTest.php", 3)
        );
        assert_eq!(
            find("C\\CalcTest", "testOwn", Some("../../etc/passwd")),
            None
        );
        Ok(())
    }
}
