//! `qa/recorded/codeception` has what Codeception 4.2.2 and 5.4.0 told in php:8.4-cli-alpine.

use super::select::{Target, targets};
use super::*;
use crate::testing::runner::{Ending, Stream};
use crate::testing::{Found, Status};
use crate::workspace::JobResult;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

macro_rules! recorded {
    ($name:literal) => {
        (
            String::from_utf8_lossy(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/qa/recorded/codeception/",
                $name,
                ".out"
            ))),
            String::from_utf8_lossy(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/qa/recorded/codeception/",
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

fn list(streams: (&str, &str)) -> Ending {
    let reader = Codeception.list_reader(&Project::default());
    read(reader, streams, &exited(0)).1
}

fn run(streams: (&str, &str), code: i32) -> (usize, Ending) {
    let reader = Codeception.run_reader(&Project::default());
    read(reader, streams, &exited(code))
}

/// The statuses by `id set`.
fn statuses(found: &[Found]) -> BTreeMap<String, Status> {
    found
        .iter()
        .map(|found| {
            let set = found.set.as_deref().unwrap_or_default();
            (
                format!("{} {set}", found.id).trim_end().to_owned(),
                found.status,
            )
        })
        .collect()
}

const CEST: &str = r"Functional::Tests\Functional\LoginCest";
const CALC: &str = r"Unit::Tests\Unit\CalcTest";

#[test]
fn every_version_lists_every_kind_and_tells_what_is_not_listed() {
    for (streams, version, roles) in [
        (recorded!("list-4"), (4, 2), ["#0", "#1"]),
        (recorded!("list-5"), (5, 4), ["\"the admin\"", "\"nobody\""]),
    ] {
        let ending = list((&streams.0, &streams.1));
        assert_eq!(ending.version, Some(version));
        assert!(ending.whole);
        let found = statuses(&ending.found);
        for id in [
            format!("{CEST}:tryLogin"),
            format!("{CEST}:tryUsers #0"),
            format!("{CEST}:tryRoles {}", roles[0]),
            format!("{CEST}:tryRoles {}", roles[1]),
            "Functional::PingCept.php".into(),
            "Functional::Sub/PingCept.php".into(),
            "Functional::sum.feature:A wrong :: sum / here".into(),
            "Functional::sum.feature:Adding more | 2, 2, 5".into(),
            format!("{CALC}:testSums \"za\u{17c}\u{f3}\u{142}\u{107} a^b\""),
            format!("{} \"second\"", r"Unit::Tests\Unit\PlainTest:testWords"),
        ] {
            assert!(found.contains_key(&id), "{version:?}: {id}: {found:#?}");
        }
        // What needs an environment is told, not listed.
        assert_eq!(found.len(), 25, "{version:?}: {found:#?}");
        assert_eq!(ending.problem, None);
        let problem = ending.note.expect("what is not listed");
        assert!(problem.contains("LoginCest:tryOnStaging"), "{problem}");
        assert!(problem.contains("OldCdest.php"), "{problem}");
        assert_eq!(
            problem.contains("Codeception 4"),
            version.0 == 4,
            "{problem}"
        );
        let titles: Vec<_> = ending
            .found
            .iter()
            .filter_map(|it| it.title.as_ref())
            .map(|title| format!("{}|{}|{}", title.suite, title.group, title.name))
            .collect();
        for title in [
            r"Functional|Tests\Functional\LoginCest|tryLogin",
            "Functional|Cept|PingCept",
            "Functional|Cept: Sub|PingCept",
            "Functional|sum.feature|Adding more",
        ] {
            assert!(titles.iter().any(|it| it == title), "{title}: {titles:#?}");
        }
    }
}

#[test]
fn every_version_tells_the_result_of_every_kind() {
    for (streams, version) in [(recorded!("run-4"), 4), (recorded!("run-5"), 5)] {
        let (live, ending) = run((&streams.0, &streams.1), 1);
        assert_eq!(live, ending.found.len(), "{version}");
        assert!(ending.whole, "{version}");
        assert_eq!(ending.problem, None, "{version}");
        let found = statuses(&ending.found);
        let expected = [
            (format!("{CEST}:tryLogin"), Status::Passed),
            (format!("{CEST}:tryWrongPassword"), Status::Failed),
            (format!("{CEST}:tryUsers #0"), Status::Passed),
            (format!("{CEST}:tryUsers #1"), Status::Failed),
            (format!("{CEST}:trySkipped"), Status::Skipped),
            ("Functional::PingCept.php".into(), Status::Passed),
            ("Functional::Sub/PingCept.php".into(), Status::Failed),
            (
                "Functional::sum.feature:Adding two numbers".into(),
                Status::Passed,
            ),
            (
                "Functional::sum.feature:A wrong :: sum / here".into(),
                Status::Failed,
            ),
            (
                "Functional::sum.feature:Adding more | 1, 1, 2".into(),
                Status::Passed,
            ),
            (
                "Functional::sum.feature:Adding more | 2, 2, 5".into(),
                Status::Failed,
            ),
            (format!("{CALC}:testBroken"), Status::Failed),
            (format!("{CALC}:testThrows"), Status::Errored),
            (format!("{CALC}:testSkipped"), Status::Skipped),
            (format!("{CALC}:testIncomplete"), Status::Incomplete),
            (format!("{CALC}:testWarns"), Status::Errored),
            (
                format!("{CALC}:testSums \"big \"one\" #2 @x/y\""),
                Status::Failed,
            ),
        ];
        for (id, status) in expected {
            assert_eq!(found.get(&id), Some(&status), "{version}: {id}");
        }
        let failed = |id: &str| {
            let found = ending.found.iter().find(|it| it.id == id);
            found.expect("the test").output.clone()
        };
        let cest = failed(&format!("{CEST}:tryWrongPassword"));
        assert!(cest.contains("-'in'"), "{cest}");
        assert!(
            cest.contains("/app/tests/Functional/LoginCest.php:21"),
            "{cest}"
        );
        assert!(!cest.contains("vendor"), "{cest}");
        assert!(!cest.contains("Command line code"), "{cest}");
        let thrown = failed(&format!("{CALC}:testThrows"));
        assert!(thrown.starts_with("RuntimeException: boom"), "{thrown}");
        assert!(thrown.contains("CalcTest.php:22"), "{thrown}");
        assert!(ending.said.contains("Codeception PHP Testing Framework"));
        assert!(!ending.said.contains("##teamcity"), "{}", ending.said);
    }
}

#[test]
fn the_test_during_which_php_ended_has_failed() {
    for (streams, code, name, finished) in [
        (recorded!("exit-4"), 255, "ExitTest:testLeaves", 2),
        (recorded!("exit-5"), 125, "ExitTest:testLeaves", 2),
        (recorded!("fatal-4"), 255, "FatalTest:testMemory", 1),
        (recorded!("fatal-5"), 255, "FatalTest:testMemory", 1),
    ] {
        let (_, ending) = run((&streams.0, &streams.1), code);
        assert!(!ending.whole, "{name}");
        assert_eq!(ending.found.len(), finished, "{name}");
        let last = ending.found.iter().find(|it| it.id.ends_with(name));
        let last = last.expect("the test");
        assert_eq!(last.status, Status::Errored, "{name}");
        assert!(last.output.contains("PHP"), "{}", last.output);
        assert!(ending.problem.is_some(), "{name}");
    }
}

#[test]
fn a_file_that_cannot_be_loaded_does_not_hide_the_others() {
    for streams in [recorded!("broken-4"), recorded!("broken-5")] {
        let ending = list((&streams.0, &streams.1));
        assert_eq!(ending.found.len(), 25);
        let problem = ending.note.expect("the broken file");
        assert!(problem.contains("BrokenTest.php"), "{problem}");
    }
}

#[test]
fn what_keeps_codeception_from_starting_is_told() {
    let missing = list(("", "##neruvik-missing\n"));
    assert_eq!(missing.version, None);
    assert!(
        missing
            .problem
            .is_some_and(|it| it.contains("vendor/bin/codecept"))
    );
    let error = list((
        "noise\n##neruvik-list\n{\"error\":\"Configuration file is invalid\",\"version\":\"5.4.0\"}\n##neruvik-end\n",
        "",
    ));
    assert_eq!(error.version, Some((5, 4)));
    assert!(!error.whole);
    assert!(
        error
            .problem
            .is_some_and(|it| it.contains("Configuration file is invalid"))
    );
    let trait_missing =
        "Fatal error: Trait \"Tests\\_generated\\UnitTesterActions\" not found in x\n";
    let (_, unbuilt) = run((trait_missing, ""), 255);
    assert!(
        unbuilt
            .problem
            .is_some_and(|it| it.contains("codecept build"))
    );
    let reader = Codeception.run_reader(&Project::default());
    let (_, nothing) = read(reader, ("", ""), &JobResult::Failed("no php".into()));
    assert!(nothing.problem.is_some_and(|it| it.contains("no php")));
}

#[test]
fn messages_that_a_test_prints_do_not_count() {
    let printed = "##teamcity[testStarted name='x' locationHint='php_qn:///a::\\Unit::A:x' flowId='1']\n##teamcity[testFinished name='x' flowId='1']\n";
    let (live, ending) = run((printed, ""), 0);
    assert_eq!((live, ending.found.len()), (0, 0));
}

fn pick(id: &str) -> Pick {
    Pick::whole(id)
}

fn set(id: &str, set: &str, file: &str) -> Pick {
    Pick {
        set: Some(set.into()),
        file: Some(file.into()),
        ..Pick::whole(id)
    }
}

/// Whether the filter of a target lets this subject through.
fn takes(target: &Target, subject: &str) -> bool {
    let argument = target.file.as_ref().unwrap_or(&target.what);
    let (_, filter) = argument.split_once(':').expect("a filter");
    assert!(!filter.contains(['^', '"', '\n']), "{filter}");
    let inner = filter
        .strip_prefix('/')
        .and_then(|filter| filter.strip_suffix("/sD"))
        .expect("delimiters");
    regex::Regex::new(&format!("(?s){}", inner.replace("\\/", "/")))
        .expect("a regular expression")
        .is_match(subject)
}

#[test]
fn a_filter_takes_the_chosen_tests_and_nothing_else() {
    let version = Some((5, 4));
    let cest = format!("{CEST}:tryUsers");
    let [one] = &targets(
        version,
        &[set(&cest, "#1", "/app/tests/Functional/LoginCest.php")],
    )[..] else {
        panic!();
    };
    assert_eq!(one.what, "Functional");
    assert!(
        one.file
            .as_ref()
            .expect("the file")
            .starts_with("/app/tests/Functional/LoginCest.php:/")
    );
    let subject = r"Tests\Functional\LoginCest:tryUsers with data set #1";
    assert!(takes(one, subject));
    for other in [
        r"Tests\Functional\LoginCest:tryUsers with data set #10",
        r"Tests\Functional\LoginCest:tryUsers with data set #0",
        r"Tests\Functional\LoginCest:tryUsersMore with data set #1",
    ] {
        assert!(!takes(one, other), "{other}");
    }
    // A name with everything that a filter or an argument could take for its own.
    let label = "\"big \"one\" #2 @x/y a^b .* \\\\\"";
    let id = format!("{CALC}:testSums");
    let [odd] = &targets(version, &[set(&id, label, "C:/app/CalcTest.php")])[..] else {
        panic!();
    };
    // A path with a colon cannot stand before the filter.
    assert_eq!(odd.file, None);
    assert!(odd.what.starts_with("Unit:/"), "{}", odd.what);
    let key = &label[1..label.len() - 1];
    for subject in [
        format!(r"Tests\Unit\CalcTest:testSums with data set {label}"),
        format!(r"Tests\Unit\CalcTest:testSums with data set #{key}"),
    ] {
        assert!(takes(odd, &subject), "{subject}");
    }
    assert!(!takes(odd, r"Tests\Unit\CalcTest:testSums"));
    // All data sets, a scenario outline and one of its rows.
    let [whole] = &targets(version, &[pick(&id)])[..] else {
        panic!();
    };
    assert!(takes(
        whole,
        r"Tests\Unit\CalcTest:testSums with data set #3"
    ));
    assert!(takes(whole, r"Tests\Unit\CalcTest:testSums"));
    assert!(!takes(whole, r"Tests\Unit\CalcTest:testSumsAll"));
    let outline = "Functional::sum.feature:Adding more";
    let [all] = &targets(version, &[pick(outline)])[..] else {
        panic!();
    };
    assert!(takes(all, "sum:Adding more | 1, 1, 2"));
    assert!(!takes(all, "sum:Adding more numbers"));
    let [row] = &targets(version, &[set(outline, "| 2, 2, 5", "x")])[..] else {
        panic!();
    };
    assert_eq!(row.what, "Functional");
    assert!(
        row.file
            .as_ref()
            .expect("the file")
            .starts_with("sum.feature:/")
    );
    assert!(takes(row, "sum:Adding more | 2, 2, 5"));
    assert!(!takes(row, "sum:Adding more | 1, 1, 2"));
}

#[test]
fn suites_and_files_get_a_program_each_and_old_versions_run_all_sets_of_a_method() {
    let all = targets(Some((5, 4)), &[]);
    assert_eq!(all[0].what, "");
    let suite = Pick {
        suite: true,
        ..Pick::whole("Unit")
    };
    assert_eq!(targets(Some((5, 4)), &[suite])[0].what, "Unit");
    let picks = [
        pick("Functional::PingCept.php"),
        pick("Functional::Sub/PingCept.php"),
        pick("Functional::sum.feature:A"),
        pick("Functional::sum.feature:B"),
        pick(&format!("{CEST}:tryLogin")),
        pick(&format!("{CALC}:testAdds")),
    ];
    let targets = targets(Some((5, 4)), &picks);
    let files: Vec<_> = targets
        .iter()
        .map(|target| {
            target
                .file
                .as_deref()
                .and_then(|it| it.split(':').next())
                .unwrap_or_else(|| target.what.split(':').next().unwrap_or_default())
        })
        .collect();
    assert_eq!(
        files,
        [
            "PingCept.php",
            "Sub/PingCept.php",
            "sum.feature",
            "Functional",
            "Unit"
        ]
    );
    // Version 4 cannot choose a data set of a test in the style of PHPUnit, but can of a Cest.
    let subject = r"Tests\Unit\CalcTest:testSums";
    let unit = set(&format!("{CALC}:testSums"), "#1", "/a/CalcTest.php");
    assert!(takes(&select::targets(Some((4, 2)), &[unit])[0], subject));
    let cest = set(&format!("{CEST}:tryUsers"), "#1", "/a/LoginCest.php");
    let cest = &select::targets(Some((4, 2)), &[cest])[0];
    assert!(!takes(cest, r"Tests\Functional\LoginCest:tryUsers"));
}

#[test]
fn a_file_that_leads_elsewhere_is_not_an_argument() {
    let version = Some((5, 4));
    for id in [
        "U::../../x/PingCept.php",
        "U::..\\x\\PingCept.php",
        "U::/etc/PingCept.php",
        "U::\\\\host\\PingCept.php",
        "U::a/../../sum.feature:Title",
    ] {
        let targets = targets(version, &[pick(id)]);
        assert_eq!(targets[0].file, None, "{id}");
        assert!(targets[0].what.starts_with("U:/"), "{id}");
    }
    let told = set("U::T:test", "#0", "/app/tests/../../TTest.php");
    assert_eq!(targets(version, &[told])[0].file, None);
}

#[test]
fn many_tests_become_several_programs() {
    let picks: Vec<_> = (0..3000)
        .map(|index| pick(&format!(r"Unit::Tests\Unit\Long{index}Test:testSomething")))
        .collect();
    let targets = targets(Some((5, 4)), &picks);
    assert!(targets.len() > 5);
    let longest = crate::testing::pcre::LONGEST + 100;
    assert!(targets.iter().all(|target| target.what.len() < longest));
}

#[test]
fn a_program_has_the_script_and_the_names_as_arguments() {
    let temp = tempfile::tempdir().expect("a directory");
    let composer = r#"{"config":{"vendor-dir":"lib","bin-dir":"-x"}}"#;
    fs::write(temp.path().join("composer.json"), composer).expect("composer.json");
    let project = Project {
        root: temp.path().to_path_buf(),
        ..Project::default()
    };
    let call = Codeception.list(&project);
    assert_eq!(call.program, "php");
    assert_eq!(call.args[0], "-r");
    assert!(call.args[1].starts_with("// "), "{}", &call.args[1][..40]);
    let rest = ["--", "lib/autoload.php", "list", "vendor/bin/codecept"];
    assert_eq!(call.args[2..], rest);
    let suite = Pick {
        suite: true,
        ..Pick::whole("-x; rm")
    };
    let calls = Codeception.run(&project, &[suite]);
    assert_eq!(calls[0].args.last().map(String::as_str), Some("-x; rm"));
    assert_eq!(calls[0].args[2], "--");
    assert_eq!(Codeception.line(&project, &[]), "vendor/bin/codecept run");
    let odd = Pick {
        suite: true,
        ..Pick::whole("-x")
    };
    let line = Codeception.line(&project, &[odd]);
    assert_eq!(line, "vendor/bin/codecept run -- -x");
    let line = Codeception.line(&project, &[pick(&format!("{CALC}:testAdds"))]);
    assert!(
        line.starts_with("vendor/bin/codecept run 'Unit:/\\A(?:"),
        "{line}"
    );
}

#[test]
fn marks_stand_at_the_tests_of_each_kind() {
    let project = |file: &str| {
        let root = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/qa/recorded/codeception/project/"
        );
        let text = fs::read_to_string(format!("{root}{file}")).expect("the file");
        let spots = Codeception.spots(&PathBuf::from(file), &text);
        spots.into_iter().map(|it| it.name).collect::<Vec<_>>()
    };
    assert_eq!(
        project("tests/Functional/LoginCest.php"),
        [
            "tryLogin",
            "tryWrongPassword",
            "tryUsers",
            "tryRoles",
            "trySkipped",
            "tryOnStaging"
        ]
    );
    assert_eq!(project("tests/Functional/Sub/PingCept.php"), ["PingCept"]);
    assert_eq!(
        project("tests/Functional/sum.feature"),
        ["Adding two numbers", "A wrong :: sum / here", "Adding more"]
    );
    assert_eq!(
        project("tests/Unit/PlainTest.php"),
        ["testPlain", "testWords"]
    );
    assert_eq!(
        project("tests/Support/FunctionalTester.php"),
        Vec::<String>::new()
    );
}

#[test]
fn a_file_tells_whose_it_is() {
    let unit = "<?php namespace T; class ATest extends \\Codeception\\Test\\Unit {}";
    let plain = "<?php class ATest extends \\PHPUnit\\Framework\\TestCase {}";
    for (path, text, own) in [
        ("tests/ACest.php", "", true),
        ("tests/ACept.php", "", true),
        ("tests/a.feature", "", true),
        ("tests/ATest.php", unit, true),
        ("tests/ATest.php", plain, false),
    ] {
        assert_eq!(owns_text(&PathBuf::from(path), text), own, "{path} {text}");
    }
}
