//! `qa/recorded/cargo` has what a real Cargo wrote.

use super::*;
use crate::testing::runner::Kit;

macro_rules! recorded {
    ($name:literal) => {
        (
            include_str!(concat!("../../../qa/recorded/cargo/", $name, ".out")),
            include_str!(concat!("../../../qa/recorded/cargo/", $name, ".err")),
        )
    };
}

fn exited() -> JobResult {
    JobResult::Exited(std::process::ExitStatus::default())
}

fn reader(run: bool) -> Box<dyn Reader> {
    let mut targets = Targets::default();
    targets.own_mains.insert("custom".into());
    if run {
        Box::new(Run {
            targets,
            ..Run::default()
        })
    } else {
        Box::new(List {
            targets,
            ..List::default()
        })
    }
}

/// Reads all of one stream before the other, which is as wrong as their order can be.
fn read(run: bool, (output, errors): (&str, &str), output_first: bool) -> Vec<Found> {
    let mut reader = reader(run);
    let mut found = Vec::new();
    let mut streams = [(Stream::Output, output), (Stream::Errors, errors)];
    if !output_first {
        streams.reverse();
    }
    for (stream, text) in streams {
        let letters: Vec<char> = text.chars().collect();
        for piece in letters.chunks(13) {
            found.extend(reader.read(stream, &piece.iter().collect::<String>()));
        }
    }
    found.extend(reader.end(&exited()).found);
    found
}

const LIB: &str = "src/lib.rs (my_probe)";
const MAIN: &str = "src/main.rs (my_probe)";
const IT: &str = "tests/it.rs (it)";
const DOC: &str = "Doc-tests my_probe";

#[test]
fn every_test_belongs_to_its_target_in_whatever_order_the_streams_come() {
    for output_first in [true, false] {
        let listed = read(false, recorded!("list"), output_first);
        let ids: Vec<_> = listed.iter().map(|found| found.id.clone()).collect();
        let expected = [
            format!("{LIB}::tests::adds"),
            format!("{LIB}::tests::panics"),
            format!("{LIB}::tests::says"),
            format!("{LIB}::tests::slow"),
            format!("{MAIN}::adds"),
            format!("{IT}::adds"),
            format!("{IT}::bad"),
            format!("{DOC}::src/lib.rs - add (line 1)"),
            format!("{DOC}::src/lib.rs - add (line 4)"),
            format!("{DOC}::src/lib.rs - add (line 7)"),
        ];
        assert_eq!(ids, expected, "{output_first}");

        let results = read(true, recorded!("run"), output_first);
        let last = |id: &str| {
            let mut results = results.iter().rev();
            let of_test = |found: &&Found| found.scope == Scope::Test && found.id == id;
            results.find(of_test).unwrap_or_else(|| panic!("{id}"))
        };
        // The names of a run are those of the list, also with `should_panic` and `compile_fail`.
        for id in &expected {
            let failed = id.ends_with("tests::adds") || id.ends_with("::bad");
            let status = match id {
                _ if failed => Status::Failed,
                _ if id.ends_with("slow") => Status::Skipped,
                _ => Status::Passed,
            };
            assert_eq!(last(id).status, status, "{id}");
        }
        let told = results.iter().filter(|found| found.scope == Scope::Test);
        assert!(told.clone().all(|found| expected.contains(&found.id)));
        assert!(last(&expected[0]).output.contains("left: 4"));
        assert_eq!(last(&expected[3]).output, "slow one");
        assert_eq!(last(&expected[6]).output, "Error: \"no\"");
        let times: Vec<_> = results
            .iter()
            .filter(|found| found.scope == Scope::Suite)
            .map(|found| (found.id.as_str(), found.time.is_some()))
            .collect();
        let suites = [LIB, MAIN, IT, DOC, DOC];
        assert_eq!(times, suites.map(|suite| (suite, true)), "{output_first}");
    }
}

#[test]
fn results_come_while_the_tests_run() {
    let mut reader = reader(true);
    let start = "     Running unittests src/lib.rs (target/debug/deps/a-0123)\n";
    assert_eq!(reader.read(Stream::Errors, start), []);
    let found = reader.read(
        Stream::Output,
        "\nrunning 2 tests\ntest b::x ... ok\ntest b",
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "src/lib.rs (a)::b::x");
    let title = found[0].title.clone().expect("a title");
    assert_eq!((title.group.as_str(), title.name.as_str()), ("b", "x"));
}

#[test]
fn what_tests_print_between_their_name_and_result_is_no_result() {
    let results = read(true, recorded!("nocapture"), false);
    let results: Vec<_> = results
        .iter()
        .filter(|found| found.scope == Scope::Test)
        .map(|found| {
            (
                found.id.rsplit("::").next().unwrap_or_default(),
                found.status,
            )
        })
        .collect();
    assert_eq!(
        results,
        [
            ("adds", Status::Failed),
            ("panics", Status::Passed),
            ("says", Status::Passed),
            ("slow", Status::Skipped),
        ]
    );
}

#[test]
fn a_program_that_dies_leaves_the_next_target_its_tests() {
    let errors = "     Running tests/a.rs (target/debug/deps/a-01)\n     Running tests/a.rs (target/debug/deps/a-02)\n";
    let output = "running 2 tests\ntest x ... ok\n\nrunning 1 test\ntest y ... ok\n\ntest result: ok. 1 passed; finished in 1.50s\n";
    let results = read(true, (output, errors), false);
    let ids: Vec<_> = results.iter().map(|found| found.id.as_str()).collect();
    // Two packages have a target with this name.
    assert_eq!(
        ids,
        [
            "tests/a.rs (a)::x",
            "tests/a.rs (a) 2::y",
            "tests/a.rs (a) 2"
        ]
    );
    assert_eq!(results[2].time, Some(Duration::from_millis(1500)));
}

fn call(line: &str) -> Call {
    let words = crate::runs::split_args(line).expect("a command");
    Call {
        program: words[0].clone(),
        args: words[1..].to_vec(),
    }
}

fn lines(calls: &[Call]) -> Vec<String> {
    let line = |call: &Call| format!("{} {}", call.program, call.args.join(" "));
    calls.iter().map(line).collect()
}

#[test]
fn only_commands_with_readable_results_are_followed() {
    let follow = |line: &str| Cargo.follow(&Project::default(), &call(line), &[]);
    for line in [
        "cargo test",
        "cargo +stable --locked t -p shop --features quick name -- --nocapture",
        "/usr/bin/cargo --color always test -vv",
        "cargo.exe test --workspace -- --format=pretty",
    ] {
        assert_eq!(follow(line), Some(vec![call(line)]), "nothing is added");
    }
    for line in [
        "cargo build",
        "cargo run test",
        "cargo test -q",
        "cargo test --quiet",
        "cargo test --no-run",
        "cargo test -- --list",
        "cargo test -- -q",
        "cargo test -- --format terse",
        "cargo --version",
        "cargo",
        "make test",
        "cargo-nextest test",
    ] {
        assert_eq!(follow(line), None, "{line}");
    }
}

#[test]
fn chosen_tests_run_in_their_targets_only() {
    let picks = [
        Pick::whole("src/lib.rs (my_probe)::tests::adds"),
        Pick::whole("tests/my-it.rs (my_it)::adds"),
        Pick::whole("Doc-tests my_probe::src/lib.rs - add (line 3)"),
        Pick::suite("src/bin/tool.rs (tool)"),
    ];
    assert_eq!(
        lines(&Cargo.run(&Project::default(), &picks)),
        [
            "cargo test --no-fail-fast --bin tool",
            "cargo test --no-fail-fast --lib --test my?it -- --exact tests::adds adds",
            "cargo test --no-fail-fast --doc -- --exact src/lib.rs - add (line 3)",
        ]
    );
    // An ID without a target can be anywhere.
    assert_eq!(
        lines(&Cargo.run(&Project::default(), &[Pick::whole("tests::zero")])),
        ["cargo test --no-fail-fast -- --exact tests::zero"]
    );
    let command = call("cargo test -p shop -- --nocapture");
    let calls = Cargo.follow(&Project::default(), &command, &picks[..1]);
    assert_eq!(
        lines(&calls.expect("a test run")),
        ["cargo test -p shop --no-fail-fast --lib -- --nocapture --exact tests::adds"]
    );
}

#[test]
fn targets_with_a_main_of_their_own_are_found_in_the_manifests() -> std::io::Result<()> {
    let manifest = "[package]\nname = \"x\"\n\n[[test]]\nname = \"with-main\" # why\nharness = false\n\n[[test]]\nname = \"usual\"\n[[bench]]\nharness = false\nname = 'speed'\n[lib]\nharness = false\nname = \"lib\"\n";
    assert_eq!(own_mains_in(manifest), ["with_main", "speed"]);
    let temp = tempfile::tempdir()?;
    for directory in ["crates/a", "target/b"] {
        std::fs::create_dir_all(temp.path().join(directory))?;
        std::fs::write(temp.path().join(directory).join("Cargo.toml"), manifest)?;
    }
    assert_eq!(own_mains(temp.path()).len(), 2);
    Ok(())
}

#[test]
fn the_number_of_tests_grows_with_every_target() {
    let mut run = Run::default();
    let errors = "     Running unittests src/lib.rs (target/debug/deps/a-0123456789abcdef)\n";
    run.read(Stream::Errors, errors);
    assert_eq!(run.count(), None);
    run.read(Stream::Output, "running 2 tests\ntest x ... ok\n");
    assert_eq!(run.count(), Some(2));
    run.read(
        Stream::Output,
        "test y ... ok\n\ntest result: ok. 2 passed\n\n",
    );
    run.read(Stream::Errors, &errors.replace("lib", "main"));
    run.read(Stream::Output, "running 1 test\n");
    assert_eq!(run.count(), Some(3));
}
