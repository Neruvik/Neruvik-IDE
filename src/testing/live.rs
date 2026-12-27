//! Tests with the real Cargo.

use super::*;
use crate::{App, Context};
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

fn settle(app: &mut App, ctx: &Context) {
    let deadline = Instant::now() + Duration::from_secs(300);
    while app.tests.busy() && Instant::now() < deadline {
        app.poll_tests(ctx);
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn cases(app: &App) -> &[Case] {
    app.tests.list().map_or(&[], |list| &list.cases)
}

#[test]
#[ignore = "uruchamia cargo test w nowym projekcie"]
fn cargo_tests_are_listed_run_and_marked() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir_all(root.join("src"))?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )?;
    let path = Path::new("src/lib.rs");
    let source = "pub fn add(a: i32, b: i32) -> i32 { a - b }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn zero() { assert_eq!(super::add(0, 0), 0); }\n    #[test]\n    fn adds() { assert_eq!(super::add(2, 2), 4); }\n}\n";
    fs::write(root.join(path), source)?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(root, &ctx);
    app.open_tab(path);
    let line = source
        .lines()
        .position(|line| line.contains("fn zero()"))
        .expect("the test function in the fixture");
    app.run_test_at(line, &ctx);
    settle(&mut app, &ctx);
    let error = |app: &App| app.tests.list().and_then(|list| list.error.clone());
    let ids = app.tests.ids();
    assert_eq!(
        ids,
        [
            "src/lib.rs (probe)::tests::adds",
            "src/lib.rs (probe)::tests::zero"
        ],
        "{:?}",
        error(&app)
    );
    assert_eq!(cases(&app)[0].status, Status::Unknown);
    assert_eq!(cases(&app)[1].status, Status::Passed);
    app.run_tests(Vec::new(), &ctx);
    settle(&mut app, &ctx);
    assert_eq!(
        app.tests.list().expect("a list").counts(),
        (1, 1, 0),
        "{:?}",
        error(&app)
    );
    let failed = &cases(&app)[0];
    assert_eq!(failed.status, Status::Failed);
    assert!(failed.output.contains("left: 0"), "{}", failed.output);
    // One test alone; the other keeps its result.
    app.run_tests(vec![Pick::whole("src/lib.rs (probe)::tests::zero")], &ctx);
    settle(&mut app, &ctx);
    assert_eq!(cases(&app)[1].status, Status::Passed);
    assert_eq!(cases(&app)[0].status, Status::Failed);
    assert_eq!(
        app.tests.status_of(Path::new("src/lib.rs"), "adds"),
        Some(Status::Failed)
    );
    Ok(())
}

/// The tests and data sets that have a result, as `class::method set`.
fn done(app: &App) -> Vec<String> {
    let known = |status: Status| status != Status::Unknown;
    let mut done = Vec::new();
    for case in cases(app) {
        if case.sets.is_empty() && known(case.status) {
            done.push(case.id.clone());
        }
        let sets = case.sets.iter().filter(|set| known(set.status));
        done.extend(sets.map(|set| format!("{} {}", case.id, set.label)));
    }
    done
}

/// `NERUVIK_TEST_PHPUNIT` has directories of projects with the tests of `qa/recorded/phpunit`, each with
/// another version of `PHPUnit`, separated like those of `PATH`. `NERUVIK_TEST_PHP` is a directory
/// with a program `php`, which can be a script that starts PHP in a container.
#[test]
#[ignore = "needs PHP and projects with PHPUnit, see NERUVIK_TEST_PHPUNIT"]
fn every_phpunit_runs_exactly_the_chosen_tests() {
    let variable = |name| std::env::var_os(name).expect("the variable is set");
    crate::workspace::set_tools_dir(Some(variable("NERUVIK_TEST_PHP").into()));
    for root in std::env::split_paths(&variable("NERUVIK_TEST_PHPUNIT")) {
        let ctx = Context::default();
        let open = || {
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.open_project(&root, &ctx);
            app.tests.choice = Choice {
                runner: Some(Runner::Phpunit.name().into()),
                place: Some(Place::Local),
            };
            app.discover_tests(&ctx);
            settle(&mut app, &ctx);
            app
        };
        let mut app = open();
        let error = |app: &App| app.tests.list().and_then(|list| list.error.clone());
        assert_eq!(error(&app), None, "{root:?}");
        assert_eq!(done(&app), Vec::<String>::new());
        let listed = cases(&app).to_vec();
        let labels = |cases: &[Case]| -> Vec<String> {
            let sets = cases.iter().flat_map(|case| &case.sets);
            sets.map(|set| set.label.clone()).collect()
        };
        assert_eq!(labels(&listed).len(), 11, "{root:?}");
        app.run_tests(Vec::new(), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(error(&app), None, "{root:?}");
        assert_eq!(done(&app).len(), 23, "{root:?}");
        // For version 9 a warning of PHP is an error.
        let summaries = ["Tests: 11 passed, 10 failed", "Tests: 10 passed, 11 failed"];
        assert!(summaries.contains(&app.status.as_str()), "{}", app.status);
        // Versions 9 and 10 list a data set whose own name has "with data set" wrongly.
        let ran = cases(&app).to_vec();
        assert_eq!(labels(&ran).len(), 11, "{root:?}");
        let failed = app.tests.list().expect("a list").failed();
        for picks in [
            vec![Pick::whole(r"App\Tests\Unit\CalcTest::testAdd")],
            vec![Pick::whole(r"App\Tests\Other\CalcTest::testInherited")],
            failed,
        ]
        .into_iter()
        .chain(labels(&ran).into_iter().map(|label| {
            vec![Pick {
                set: Some(label),
                ..Pick::whole(r"App\Tests\Unit\CalcTest::testSets")
            }]
        })) {
            let list = app.tests.lists.get_mut(&Runner::Phpunit).expect("a list");
            let version = list.version;
            *list = List::default();
            list.version = version;
            app.run_tests(picks.clone(), &ctx);
            settle(&mut app, &ctx);
            let mut expected: Vec<_> = picks
                .iter()
                .map(|pick| match &pick.set {
                    Some(set) => format!("{} {set}", pick.id),
                    None => pick.id.clone(),
                })
                .collect();
            let mut done = done(&app);
            expected.sort();
            done.sort();
            assert_eq!(done, expected, "{root:?}: {:?}", error(&app));
        }
    }
}

/// `NERUVIK_TEST_CODECEPTION` has directories of projects with the tests of
/// `qa/recorded/codeception/project`, each with another version of Codeception; `NERUVIK_TEST_PHP`
/// is as above.
#[test]
#[ignore = "needs PHP and projects with Codeception, see NERUVIK_TEST_CODECEPTION"]
fn every_codeception_runs_exactly_the_chosen_tests() {
    let variable = |name| std::env::var_os(name).expect("the variable is set");
    crate::workspace::set_tools_dir(Some(variable("NERUVIK_TEST_PHP").into()));
    for root in std::env::split_paths(&variable("NERUVIK_TEST_CODECEPTION")) {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.tests.choice = Choice {
            runner: Some(Runner::Codeception.name().into()),
            place: Some(Place::Local),
        };
        app.discover_tests(&ctx);
        settle(&mut app, &ctx);
        let error = |app: &App| app.tests.list().and_then(|list| list.error.clone());
        assert_eq!(done(&app), Vec::<String>::new(), "{:?}", error(&app));
        let version = app.tests.list().and_then(|list| list.version);
        let old = version.is_some_and(|(major, _)| major < 5);
        app.run_tests(Vec::new(), &ctx);
        settle(&mut app, &ctx);
        assert_eq!(error(&app), None, "{root:?}");
        // Version 4 lists the test of an environment as one that needs it too.
        assert_eq!(done(&app).len(), 25, "{root:?}");
        assert_eq!(app.status, "Tests: 11 passed, 11 failed", "{root:?}");
        let ran = cases(&app).to_vec();
        let pick = |case: &Case, set: Option<&str>| Pick {
            id: case.id.clone(),
            set: set.map(str::to_owned),
            file: case.file.clone(),
            suite: false,
        };
        // Every test and every data set alone, and then only what failed.
        let mut choices: Vec<Vec<Pick>> = Vec::new();
        for case in &ran {
            if case.sets.is_empty() {
                choices.push(vec![pick(case, None)]);
            }
            choices.extend(
                case.sets
                    .iter()
                    .map(|set| vec![pick(case, Some(&set.label))]),
            );
        }
        choices.push(app.tests.list().expect("a list").failed());
        for picks in choices {
            let list = app
                .tests
                .lists
                .get_mut(&Runner::Codeception)
                .expect("a list");
            let version = list.version;
            *list = List::default();
            list.version = version;
            app.run_tests(picks.clone(), &ctx);
            settle(&mut app, &ctx);
            let mut expected = Vec::new();
            for pick in &picks {
                let case = ran.iter().find(|case| case.id == pick.id).expect("listed");
                let class = pick.id.rsplit_once(':').map_or("", |(class, _)| class);
                // Version 4 runs all data sets of a test in the style of PHPUnit.
                let all = old && !class.ends_with("Cest") && !pick.id.contains(".feature:");
                match &pick.set {
                    Some(_) if all => {
                        let sets = case.sets.iter();
                        expected.extend(sets.map(|set| format!("{} {}", case.id, set.label)));
                    }
                    Some(set) => expected.push(format!("{} {set}", case.id)),
                    None => expected.push(case.id.clone()),
                }
            }
            let mut done = done(&app);
            expected.sort();
            expected.dedup();
            done.sort();
            assert_eq!(done, expected, "{root:?} {picks:?}: {:?}", error(&app));
        }
    }
}

/// The same projects as above, run by a configuration with the usual command.
#[test]
#[ignore = "needs PHP and projects, see NERUVIK_TEST_PHPUNIT and NERUVIK_TEST_CODECEPTION"]
fn configurations_of_php_have_results_and_their_usual_output() {
    let variable = |name| std::env::var_os(name).unwrap_or_default();
    crate::workspace::set_tools_dir(Some(variable("NERUVIK_TEST_PHP").into()));
    let phpunit = variable("NERUVIK_TEST_PHPUNIT");
    let codeception = variable("NERUVIK_TEST_CODECEPTION");
    let phpunit = std::env::split_paths(&phpunit).map(|root| (root, "vendor/bin/phpunit", 23));
    let codeception =
        std::env::split_paths(&codeception).map(|root| (root, "vendor/bin/codecept run", 25));
    let projects = phpunit.chain(codeception);
    for (root, args, tests) in projects.filter(|(root, ..)| root.is_dir()) {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        let config = crate::RunConfig {
            name: "Tests".into(),
            program: "php".into(),
            args: args.into(),
            directory: ".".into(),
            ..crate::RunConfig::default()
        };
        let follow = |app: &mut App, picks: Vec<Pick>| {
            if picks.is_empty() {
                let key = crate::execution::Key::Script("tests".into());
                app.start_run(crate::execution::Start::new(key, config.clone()), &ctx);
            } else {
                let id = app.execution.runs.shown().expect("a run").id;
                app.run_picked_again(id, picks, &ctx);
            }
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                app.poll_programs(&ctx);
                app.poll_tests(&ctx);
                let tab = app.execution.runs.shown().expect("a run");
                let results = tab.tests.as_ref().expect("a run of tests");
                if !tab.console.is_active() && !results.is_active() {
                    break;
                }
                assert!(Instant::now() < deadline, "{root:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        follow(&mut app, Vec::new());
        let look = |app: &App| {
            let tab = app.execution.runs.shown().expect("a run");
            let list = &tab.tests.as_ref().expect("a run of tests").list;
            let sets = list.cases.iter().map(|case| case.sets.len().max(1));
            let log = tab.console.log().to_owned();
            assert!(!log.contains("##teamcity[test"), "{log}");
            assert!(!log.contains("<testsuite") && !log.contains("#!/"), "{log}");
            (sets.sum::<usize>(), list.failed(), list.progress(), log)
        };
        let (count, failed, (done, _), log) = look(&app);
        assert_eq!((count, done), (tests, tests), "{root:?}: {log}");
        assert!(
            log.contains(" by Sebastian Bergmann") || log.contains("Codeception PHP"),
            "{log}"
        );
        assert!(log.contains("Tests: "), "the summary: {log}");
        let ended = failed.len();
        follow(&mut app, failed);
        let (count, failed, (done, _), log) = look(&app);
        assert_eq!((count, failed.len()), (tests, ended), "{root:?}: {log}");
        assert!(done >= ended && done < tests, "{root:?}: {done}: {log}");
    }
}
