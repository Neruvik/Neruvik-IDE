//! `qa/recorded/phpunit` has what real versions of `PHPUnit` wrote in php:8.4-cli-alpine: 9.6.39, 10.5.67,
//! 11.5.58, 12.5.51 and 13.5.6.

use super::*;
use crate::testing::runner::{Ending, Stream};
use crate::testing::{Found, Scope, Status};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

macro_rules! recorded {
    ($name:literal) => {
        (
            String::from_utf8_lossy(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/qa/recorded/phpunit/",
                $name,
                ".out"
            ))),
            String::from_utf8_lossy(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/qa/recorded/phpunit/",
                $name,
                ".err"
            ))),
        )
    };
}

fn exited(code: i32) -> JobResult {
    #[cfg(unix)]
    let status = std::os::unix::process::ExitStatusExt::from_raw(code << 8);
    #[cfg(windows)]
    let status = std::os::windows::process::ExitStatusExt::from_raw(code.unsigned_abs());
    JobResult::Exited(status)
}

/// Reads two streams in small pieces that take turns.
fn read(mut reader: Box<dyn Reader>, streams: (&str, &str), result: &JobResult) -> (usize, Ending) {
    let pieces = |text: &str| -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        chars
            .chunks(97)
            .map(|piece| piece.iter().collect())
            .collect()
    };
    let (output, errors) = (pieces(streams.0), pieces(streams.1));
    let mut live = 0;
    for index in 0..output.len().max(errors.len()) {
        for (stream, pieces) in [(Stream::Output, &output), (Stream::Errors, &errors)] {
            if let Some(piece) = pieces.get(index) {
                let found = reader.read(stream, piece).into_iter();
                live += found
                    .filter(|found| found.status != Status::Running)
                    .count();
            }
        }
    }
    (live, reader.end(result))
}

fn run(streams: (&str, &str), code: i32) -> (usize, Ending) {
    let reader = Phpunit.run_reader(&Project::default());
    read(reader, streams, &exited(code))
}

fn list(streams: (&str, &str), code: i32) -> Ending {
    let reader = Phpunit.list_reader(&Project::default());
    read(reader, streams, &exited(code)).1
}

fn by_name(found: &[Found]) -> BTreeMap<String, &Found> {
    found
        .iter()
        .map(|found| {
            let id = found.id.replace("App\\Tests\\", "");
            let set = found.set.as_deref();
            (set.map_or(id.clone(), |set| format!("{id} {set}")), found)
        })
        .collect()
}

#[test]
fn lists_of_all_versions_have_the_tests_with_their_data_sets() {
    let lists = [
        (recorded!("list-9"), 9),
        (recorded!("list-10"), 10),
        (recorded!("list-11"), 11),
        (recorded!("list-13"), 13),
    ];
    for ((output, errors), version) in lists {
        let ending = list((&output, &errors), 0);
        assert_eq!(ending.problem, None, "{version}");
        assert_eq!(ending.version.map(|it| it.0), Some(version));
        let found = by_name(&ending.found);
        // 23 of the calculator, 8 of the shapes and 2 of the setup.
        assert_eq!(found.len(), 33, "{version}: {:#?}", found.keys());
        for name in [
            "Other\\CalcTest::testInherited",
            "Unit\\CalcTest::it_works",
            "Unit\\CalcTest::testSets #1",
            "Unit\\CalcTest::testSets \"named\"",
            "Unit\\CalcTest::testSets \"with \"quote\" and 'single'\"",
            "Unit\\CalcTest::testSets \"za\u{17c}\u{f3}\u{142}\u{107} #1 @x\"",
            "Unit\\CalcTest::testSets \"new\nline\"",
            "Unit\\CalcTest::testSets \"has::colons\"",
        ] {
            let found = found
                .get(name)
                .unwrap_or_else(|| panic!("{version}: {name}"));
            let file = found.file.is_some();
            assert_eq!(file, version >= 11, "{version}: the file");
        }
    }
}

/// What every version has to say about the recorded tests: the status, and a part of the text.
fn expected(version: u32) -> Vec<(&'static str, Status, &'static str)> {
    let old = version == 9;
    vec![
        ("Unit\\CalcTest::testAdd", Status::Passed, ""),
        (
            "Unit\\CalcTest::testAddMore",
            Status::Failed,
            "Failed asserting that 4 is identical to 5.",
        ),
        (
            "Unit\\CalcTest::testAddMore",
            Status::Failed,
            "hello ##teamcity[x] <xml>",
        ),
        (
            "Unit\\CalcTest::testAddMore",
            Status::Failed,
            "/app/tests/Unit/CalcTest.php:13",
        ),
        (
            "Unit\\CalcTest::testError",
            Status::Errored,
            "DivisionByZeroError: Division by zero",
        ),
        ("Unit\\CalcTest::testSkipped", Status::Skipped, "no ext"),
        (
            "Unit\\CalcTest::testIncomplete",
            if old {
                Status::Skipped
            } else {
                Status::Incomplete
            },
            "later",
        ),
        (
            "Unit\\CalcTest::testRisky",
            Status::Risky,
            "did not perform any assertions",
        ),
        (
            "Unit\\CalcTest::testWarning",
            match version {
                9 => Status::Errored,
                // Its reports do not name the tests with warnings.
                10 => Status::Passed,
                _ => Status::Warned,
            },
            if version == 10 {
                ""
            } else {
                "Undefined array key \"x\""
            },
        ),
        ("Unit\\CalcTest::it_works", Status::Passed, ""),
        ("Unit\\CalcTest::testSets #0", Status::Passed, ""),
        ("Unit\\CalcTest::testSets #1", Status::Failed, "set 2"),
        ("Unit\\CalcTest::testSets \"named\"", Status::Passed, ""),
        (
            "Unit\\CalcTest::testSets \"za\u{17c}\u{f3}\u{142}\u{107} #1 @x\"",
            Status::Failed,
            "set 5",
        ),
        (
            "Unit\\CalcTest::testSets \"new\nline\"",
            Status::Failed,
            "set 6",
        ),
        (
            "Unit\\CalcTest::testSets \"a.*b (x) [y] | /z/\"",
            Status::Failed,
            "set 7",
        ),
        ("Other\\CalcTest::testInherited", Status::Passed, ""),
        (
            "Other\\CalcTest::testFromTrait",
            Status::Failed,
            "false is true",
        ),
        (
            "ShapeTest::testExpect",
            Status::Failed,
            "\"RuntimeException\" is thrown",
        ),
        (
            "ShapeTest::testDiff",
            Status::Failed,
            "-    'a' => 1\n+    'a' => 2",
        ),
        (
            "ShapeTest::testNested",
            Status::Errored,
            "LogicException: outer",
        ),
        ("ShapeTest::testEcho", Status::Passed, ""),
        (
            "ShapeTest::testDepends",
            Status::Skipped,
            "ShapeTest::testExpect",
        ),
    ]
}

#[test]
fn runs_of_all_versions_give_the_same_results() {
    let runs = [
        (recorded!("run-9"), 9),
        (recorded!("run-10"), 10),
        (recorded!("run-11"), 11),
        (recorded!("run-12"), 12),
        (recorded!("run-13"), 13),
    ];
    for ((output, errors), version) in runs {
        let (live, ending) = run((&output, &errors), 2);
        assert_eq!(ending.problem, None, "{version}");
        assert!(live >= 32, "{version}: {live} came while it ran");
        let found = by_name(&ending.found);
        let old = version == 9;
        for (name, status, text) in expected(version) {
            let found = found
                .get(name)
                .unwrap_or_else(|| panic!("{version}: {name}"));
            assert_eq!(found.status, status, "{version}: {name}: {}", found.output);
            assert!(
                found.output.contains(text),
                "{version}: {name}: {}",
                found.output
            );
            assert!(!found.output.starts_with(&found.id), "{version}: {name}");
        }
        // `setUpBeforeClass` failed: version 9 tells it about the first test, others about the class.
        let (name, text) = if old {
            ("SetupTest::testA", "no database")
        } else {
            ("SetupTest", "no database")
        };
        assert_eq!(found[name].status, Status::Errored, "{version}");
        assert!(found[name].output.contains(text), "{version}");
    }
}

#[test]
fn tests_that_end_before_they_run_have_the_right_state() {
    let runs = [
        (recorded!("prep-9"), 9),
        (recorded!("prep-10"), 10),
        (recorded!("prep-11"), 11),
        (recorded!("prep-12"), 12),
        (recorded!("prep-13"), 13),
    ];
    for ((output, errors), version) in runs {
        let (_, ending) = run((&output, &errors), 2);
        assert_eq!(ending.problem, None, "{version}");
        assert!(ending.whole, "{version}");
        let mut list = crate::testing::List::default();
        let known = by_name(&ending.found);
        let mut listed: Vec<_> = known
            .values()
            .filter(|found| found.scope != Scope::Group)
            .map(|found| (*found).clone())
            .collect();
        for name in ["ClassSkipsTest::testOne", "ClassSkipsTest::testTwo"] {
            listed.push(Found::new(name, Status::Unknown));
        }
        list.relist(listed, false);
        list.start(&[]);
        list.take(ending.found);
        assert_eq!(list.finish(true), 0, "{version}: tests without a result");
        for (id, status, text) in [
            ("ClassSkipsTest::testOne", Status::Skipped, "no database"),
            ("ClassSkipsTest::testTwo", Status::Skipped, "no database"),
            ("RequiresClassTest::testNeeds", Status::Skipped, "nope"),
            ("RequiresTest::testNeeds", Status::Skipped, "nope"),
            ("RequiresTest::testFree", Status::Passed, ""),
            ("SetUpFailsTest::testPlain", Status::Errored, "no service"),
            ("SetUpSkipsTest::testPlain", Status::Skipped, "not here"),
            (
                "TearDownFailsTest::testPlain",
                Status::Errored,
                "cannot clean",
            ),
            ("PrepTest::testLast", Status::Passed, ""),
        ] {
            let case = list.case(id).unwrap_or_else(|| panic!("{version}: {id}"));
            assert_eq!(case.status, status, "{version}: {id}: {}", case.output);
            assert!(
                case.output.contains(text),
                "{version}: {id}: {}",
                case.output
            );
        }
        let sets = &list
            .case("SetUpFailsTest::testSets")
            .expect("the method")
            .sets;
        let labels: Vec<_> = sets.iter().map(|set| set.label.as_str()).collect();
        assert_eq!(labels, ["\"two\"", "#0"], "{version}");
        assert!(
            sets.iter().all(|set| set.status == Status::Errored),
            "{version}"
        );
    }
}

#[test]
fn a_program_that_ends_early_leaves_no_test_passed_by_mistake() {
    for ((output, errors), code, method, text) in [
        (recorded!("exit-9"), 0, "ExitTest::testExits", "no newline"),
        (recorded!("exit-11"), 0, "ExitTest::testExits", "no newline"),
        (
            recorded!("exit-13"),
            2,
            "ExitTest::testExits",
            "Premature end of PHP process",
        ),
        (
            recorded!("fatal-9"),
            255,
            "FatalTest::testFatal",
            "Allowed memory size",
        ),
        (
            recorded!("fatal-11"),
            255,
            "FatalTest::testFatal",
            "Allowed memory size",
        ),
    ] {
        let (_, ending) = run((&output, &errors), code);
        let found = by_name(&ending.found);
        assert_eq!(found[method].status, Status::Errored);
        assert!(
            found[method].output.contains(text),
            "{}",
            found[method].output
        );
        let one = method
            .replace("testExits", "testOne")
            .replace("testFatal", "testOne");
        assert_eq!(found[&one].status, Status::Passed);
        assert_eq!(found.len(), 2, "the third one did not run");
        let problem = ending.problem.expect("it is told");
        assert!(problem.contains("1 of 3 finished"), "{problem}");
        // Stopped by the person, nothing is wrong.
        let reader = Phpunit.run_reader(&Project::default());
        let (_, ending) = read(reader, (&output, &errors), &JobResult::Stopped);
        assert_eq!(ending.problem, None);
        assert_eq!(ending.found.len(), 1);
    }
}

#[test]
fn a_run_that_stops_at_the_first_failure_or_fails_by_itself_is_told() {
    let (output, errors) = recorded!("badset-13");
    let errors = errors.replace("Test Triggered PHPUnit Error", "Other");
    let (_, ending) = run((&output, &errors), 0);
    assert_eq!((ending.problem, ending.whole), (None, true));
    let (_, ending) = run((&output, &errors), 1);
    let problem = ending.problem.expect("no test failed, but the run did");
    assert!(problem.contains("No test failed"), "{problem}");
    let more = output.replace("count='1'", "count='9'");
    let (_, ending) = run((&more, &errors), 1);
    let problem = ending.problem.expect("some did not run");
    assert!(problem.contains("after 1 of 9 tests"), "{problem}");
    assert!(!ending.whole);
}

#[test]
fn a_broken_data_provider_is_told() {
    for (output, errors) in [recorded!("badset-11"), recorded!("badset-13")] {
        let (_, ending) = run((&output, &errors), 2);
        let found = by_name(&ending.found);
        assert_eq!(found["BadSetTest::testGood"].status, Status::Passed);
        assert_eq!(found["BadSetTest::testBad"].status, Status::Errored);
        assert!(
            found["BadSetTest::testBad"]
                .output
                .contains("provider broke")
        );
    }
    let (output, errors) = recorded!("badset-9");
    let (_, ending) = run((&output, &errors), 2);
    assert!(
        ending
            .problem
            .is_some_and(|it| it.contains("BadSetTest::testBad"))
    );
}

#[test]
fn a_cut_or_mixed_up_report_does_no_harm() {
    let (output, errors) = recorded!("run-13");
    let whole = run((&output, &errors), 2).1.found.len();
    for part in 0..40 {
        let cut = |text: &str| text[..text.floor_char_boundary(text.len() * part / 40)].to_owned();
        run((&cut(&output), &cut(&errors)), 2);
        // Without the report from the end the messages still have every result.
        let (_, ending) = run((&output, &cut(&errors)), 2);
        assert!(ending.found.len() >= whole, "{part}");
        list((&cut(&output), &cut(&errors)), 2);
    }
}

#[test]
fn the_program_that_is_not_there_is_told_with_what_to_do() {
    for ending in [
        run(("Could not open input file: vendor/bin/phpunit\n", ""), 1).1,
        list(("Could not open input file: vendor/bin/phpunit\n", ""), 1),
    ] {
        let problem = ending.problem.expect("a problem");
        assert!(
            problem.contains("composer require --dev phpunit/phpunit"),
            "{problem}"
        );
    }
}

fn picks(id: &str, file: Option<&str>) -> [Pick; 1] {
    [Pick {
        file: file.map(str::to_owned),
        ..Pick::whole(id)
    }]
}

#[test]
fn the_settings_of_the_project_decide_the_arguments() -> std::io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let project = Project {
        root: root.to_path_buf(),
        version: None,
        temporary: "/tmp".into(),
    };
    assert!(!Phpunit.detect(root));
    fs::create_dir_all(root.join("vendor/bin"))?;
    fs::write(root.join("vendor/bin/phpunit"), "")?;
    fs::create_dir(root.join("tests"))?;
    assert!(Phpunit.detect(root));
    let list = ["--no-logging", "--list-tests-xml", "php://stdout"];
    let args = Phpunit.list(&project).args;
    assert_eq!(
        args,
        ["vendor/bin/phpunit", list[0], list[1], list[2], "tests"]
    );
    fs::write(root.join("phpunit.dist.xml"), "")?;
    let args = Phpunit.list(&project).args;
    assert_eq!(
        args[..3],
        ["vendor/bin/phpunit", "--configuration", "phpunit.dist.xml"]
    );
    assert_eq!(args[3..], list);
    fs::remove_dir_all(root.join("vendor"))?;
    fs::write(root.join("phpunit.xml"), "")?;
    assert!(Phpunit.detect(root), "the program can be only in a target");
    assert_eq!(
        Phpunit.list(&project).args,
        ["vendor/bin/phpunit", list[0], list[1], list[2]]
    );
    for (composer, expected) in [
        (r#"{"config": {"bin-dir": "bin"}}"#, "bin/phpunit"),
        (r#"{"config": {"vendor-dir": "lib/"}}"#, "lib/bin/phpunit"),
        (
            r#"{"config": {"bin-dir": "{$vendor-dir}/run"}}"#,
            "vendor/run/phpunit",
        ),
        (
            r#"{"config": {"bin-dir": "../../evil"}}"#,
            "vendor/bin/phpunit",
        ),
        (r#"{"config": {"bin-dir": "/evil"}}"#, "vendor/bin/phpunit"),
        (r#"{"config": {"bin-dir": "-d"}}"#, "vendor/bin/phpunit"),
        ("{broken", "vendor/bin/phpunit"),
    ] {
        fs::write(root.join("composer.json"), composer)?;
        assert_eq!(Phpunit.list(&project).args[0], expected, "{composer}");
    }
    Ok(())
}

#[test]
fn a_run_knows_its_version_and_reads_only_the_file_it_needs() {
    let args = |version, picks: &[Pick]| {
        let project = Project {
            root: PathBuf::from("/nowhere"),
            version,
            temporary: "/tmp".into(),
        };
        Phpunit.run(&project, picks).remove(0).args
    };
    let has = |args: &[String], option: &str| args.iter().any(|arg| arg == option);
    assert!(
        !args(None, &[])
            .iter()
            .any(|arg| arg.starts_with("--do-not"))
    );
    let old = args(Some((10, 5)), &[]);
    assert!(has(&old, "--do-not-cache-result") && !has(&old, "--log-events-text"));
    let new = args(Some((13, 5)), &[]);
    assert!(has(&new, "--do-not-record-test-run-history") && has(&new, "--log-events-text"));
    assert!(has(&args(Some((13, 3)), &[]), "--do-not-cache-result"));
    // A cache directory that the user of a container cannot write stops newer versions.
    for (version, moved) in [((9, 6), false), ((10, 0), true), ((13, 5), true)] {
        let args = args(Some(version), &[]);
        assert_eq!(has(&args, "--cache-directory") && has(&args, "/tmp"), moved);
        assert!(has(&args, "--no-logging"));
    }

    let id = "App\\CalcTest::testAdd";
    let one = args(None, &picks(id, Some("/app/tests/CalcTest.php")));
    assert_eq!(
        one.last().map(String::as_str),
        Some("/app/tests/CalcTest.php")
    );
    // A file with another name need not have the class where PHPUnit looks for it.
    let other = args(None, &picks(id, Some("/app/tests/AllTests.php")));
    assert_eq!(
        other.last().map(String::as_str),
        Some("/^(?:App\\\\CalcTest::(?:testAdd(?: .*)?))$/sD")
    );
}
