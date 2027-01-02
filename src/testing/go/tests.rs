//! `qa/recorded/go` has what a real `go test` wrote.

use super::*;
use crate::testing::Status;
use crate::testing::explorer::List as Results;

const RUN: &str = include_str!("../../../qa/recorded/go/run.out");

fn pieces(text: &str) -> Vec<String> {
    let letters: Vec<char> = text.chars().collect();
    let pieces = letters.chunks(101);
    pieces.map(|piece| piece.iter().collect()).collect()
}

fn read(reader: &mut dyn Reader, text: &str) -> Vec<Found> {
    let pieces = pieces(text).into_iter();
    pieces
        .flat_map(|piece| reader.read(Stream::Output, &piece))
        .collect()
}

fn exited() -> JobResult {
    JobResult::Exited(std::process::ExitStatus::default())
}

#[test]
fn a_list_has_the_tests_of_each_package() {
    let mut reader = Box::new(List::default());
    let list = "TestAdd\nTestSub\nok  \texample.com/calc\t0.002s\nTestOther\nok  \texample.com/other\t0.001s\n";
    assert_eq!(read(&mut *reader, list), []);
    let found = reader.end(&exited()).found;
    let ids: Vec<_> = found.iter().map(|found| found.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "example.com/calc::TestAdd",
            "example.com/calc::TestSub",
            "example.com/other::TestOther"
        ]
    );
}

#[test]
fn tests_have_their_subtests_and_times() {
    let mut reader = Box::new(Run {
        module: Some("example.com/calc".into()),
        ..Run::default()
    });
    let mut list = Results::default();
    let live = read(&mut *reader, RUN);
    let running = live.iter().filter(|found| found.status == Status::Running);
    assert_eq!(running.count(), 7, "it tells what runs");
    list.take(live);
    let ending = reader.end(&exited());
    assert_eq!(ending.found, []);
    let problem = ending.problem.expect("a package does not compile");
    assert!(problem.contains("undefined: nope"), "{problem}");

    let case = |id: &str| list.case(id).unwrap_or_else(|| panic!("{id}"));
    let add = case("example.com/calc::TestAdd");
    assert_eq!(add.status, Status::Passed);
    assert_eq!(add.time, Some(Duration::from_millis(20)));
    assert_eq!(add.output, "hello");
    let sub = case("example.com/calc::TestSub");
    assert_eq!(sub.status, Status::Failed);
    let sets: Vec<_> = sub
        .sets
        .iter()
        .map(|set| (set.label.as_str(), set.status))
        .collect();
    assert_eq!(
        sets,
        [
            ("ok_one", Status::Passed),
            ("bad", Status::Failed),
            ("bad/deep", Status::Failed)
        ]
    );
    assert_eq!(sub.sets[2].output, "    calc_test.go:6: got 4, want 2");
    let skipped = case("example.com/calc::TestSkip");
    assert_eq!(skipped.status, Status::Skipped);
    // Its file is named with the directory of its package.
    let died = case("example.com/calc/sub::TestAdd");
    assert_eq!(died.status, Status::Failed);
    assert!(died.output.starts_with("panic: boom"), "{}", died.output);
    assert!(list.times.contains_key("example.com/calc"));
    assert_eq!(
        in_project("    a_test.go:6: x\n", "sub"),
        "    sub/a_test.go:6: x\n"
    );
}

#[test]
fn tests_of_a_program_that_died_have_an_error() {
    let mut reader = Run::default();
    let text = "{\"Action\":\"run\",\"Package\":\"p\",\"Test\":\"TestA\"}\n{\"Action\":\"fail\",\"Package\":\"p\",\"Elapsed\":0.1}\n";
    let found = read(&mut reader, text);
    assert_eq!(found[1].id, "p::TestA");
    assert_eq!(found[1].status, Status::Errored);
}

#[test]
fn the_console_shows_the_usual_text() {
    let mut screen = Text::default();
    let mut shown: String = pieces(RUN)
        .iter()
        .map(|piece| screen.show(Stream::Output, piece))
        .collect();
    shown.push_str(&screen.end());
    // As `go test` without `-json`, but for the order, the indentation and what differs each time.
    let lines = |text: &str| {
        let lines = text.lines().map(str::trim);
        let kept = lines.filter(|line| {
            !line.is_empty()
                && *line != "FAIL"
                && !line.starts_with(['/', 'g'])
                && !line.contains(['(', '\t'])
        });
        let mut lines: Vec<_> = kept.map(str::to_owned).collect();
        lines.sort();
        lines
    };
    let plain = include_str!("../../../qa/recorded/go/plain.out");
    let mut expected = lines(plain);
    // The compiler writes to the standard error then.
    expected.extend(lines("# x\nbroken/b_test.go:3:28: undefined: nope"));
    expected.retain(|line| !line.starts_with('#'));
    expected.sort();
    let mut shown_lines = lines(&shown);
    shown_lines.retain(|line| !line.starts_with('#'));
    assert_eq!(shown_lines, expected, "{shown}");
    assert!(!shown.contains("=== RUN") && !shown.contains("--- PASS"));
    assert!(!shown.contains("{\"Time\""));
}

#[test]
fn a_package_that_passed_is_one_line() {
    let event = |action: &str, test: &str, output: &str| {
        let test = if test.is_empty() {
            String::new()
        } else {
            format!(",\"Test\":\"{test}\"")
        };
        format!("{{\"Action\":\"{action}\",\"Package\":\"p\"{test},\"Output\":\"{output}\"}}\n")
    };
    let text = [
        event("output", "TestA", "=== RUN   TestA\\n"),
        event("output", "TestA", "hello\\n"),
        event("output", "TestA", "--- PASS: TestA (0.00s)\\n"),
        event("output", "", "PASS\\n"),
        event("output", "", "ok  \\tp\\t0.1s\\n"),
        event("pass", "", ""),
    ]
    .concat();
    assert_eq!(
        Text::default().show(Stream::Output, &text),
        "ok  \tp\t0.1s\n"
    );
    let mut chatty = Text {
        chatty: true,
        ..Text::default()
    };
    assert!(
        chatty
            .show(Stream::Output, &text)
            .starts_with("=== RUN   TestA\nhello\n")
    );
}

fn call(line: &str) -> Call {
    let mut words = line.split(' ');
    Call::new(words.next().unwrap_or_default(), words)
}

fn follow(line: &str, picks: &[Pick]) -> Option<Vec<String>> {
    let calls = Go.follow(&Project::default(), &call(line), picks)?;
    let line = |call: &Call| format!("{} {}", call.program, call.args.join(" "));
    Some(calls.iter().map(line).collect())
}

#[test]
fn the_command_of_a_configuration_only_gets_json() {
    assert_eq!(
        follow("go test -race ./... -args -list", &[]).as_deref(),
        Some(&["go test -json -race ./... -args -list".to_owned()][..])
    );
    assert_eq!(
        follow("go -C sub test", &[]).as_deref(),
        Some(&["go -C sub test -json".to_owned()][..])
    );
    for line in [
        "go build ./...",
        "go vet test",
        "go test -json ./...",
        "go test -list . ./...",
        "go test -c",
        "gotestsum test",
    ] {
        assert_eq!(follow(line, &[]), None, "{line}");
    }
}

#[test]
fn chosen_tests_and_subtests_run_alone() {
    let set = |set: &str| Pick {
        set: Some(set.into()),
        ..Pick::whole("m/a::TestX")
    };
    let picks = [
        Pick::whole("m/b::TestY"),
        Pick::whole("m/a::TestZ"),
        set("a.b/c"),
        Pick::suite("m/c"),
    ];
    assert_eq!(
        follow("go test -v -run TestOld -count 1 ./... -args x", &picks),
        Some(vec![
            "go test -json -v -count 1 m/c -args x".to_owned(),
            "go test -json -v -count 1 -run ^(TestY|TestZ)$ m/a m/b -args x".to_owned(),
            "go test -json -v -count 1 -run ^TestX$/^a\\.b$/^c$ m/a -args x".to_owned(),
        ])
    );
    let calls = Go.run(&Project::default(), &[set("a/x"), set("b")]);
    assert_eq!(calls[0].args[3], "^TestX$/^(a|b)$");
}
