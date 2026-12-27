use super::*;

fn part(parts: &[Part], kind: Kind) -> String {
    let part = parts.iter().find(|part| part.kind == kind);
    part.map_or_default(|part| part.lines.join("\n"))
}

fn failed(runner: Runner, text: &str) -> Vec<Part> {
    explain(runner, Status::Failed, text)
}

#[test]
fn both_forms_of_a_difference_in_php_are_read() {
    let diff = "Failed asserting that two arrays are identical.\n--- Expected\n+++ Actual\n@@ @@\n Array &0 [\n-    'a' => 1\n+    'a' => 2\n ]\n\n/app/tests/A.php:9\n/app/vendor/x.php:3\n\nprinted";
    let parts = failed(Runner::Phpunit, diff);
    assert_eq!(part(&parts, Kind::Expected), "Array &0 [\n    'a' => 1\n]");
    assert_eq!(part(&parts, Kind::Actual), "Array &0 [\n    'a' => 2\n]");
    assert_eq!(
        part(&parts, Kind::Trace),
        "/app/tests/A.php:9\n/app/vendor/x.php:3"
    );
    assert_eq!(part(&parts, Kind::Output), "printed");
    let whole = "no\n\n--- Expected\none\ntwo\n+++ Actual\nthree\n\n/app/tests/A.php:9";
    let parts = failed(Runner::Codeception, whole);
    assert_eq!(part(&parts, Kind::Expected), "one\ntwo");
    assert_eq!(part(&parts, Kind::Actual), "three");
    let parts = failed(
        Runner::Phpunit,
        "Failed asserting that 4 is identical to 5.",
    );
    assert_eq!(part(&parts, Kind::Expected), "5");
    assert_eq!(part(&parts, Kind::Actual), "4");
}

#[test]
fn a_panic_of_rust_has_its_message_values_and_place() {
    let text = "printed\n\nthread 'tests::adds' (31426) panicked at src/lib.rs:13:25:\nassertion `left == right` failed: sum\n  left: [\n    4,\n]\n right: 5\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace";
    let parts = failed(Runner::Cargo, text);
    let kinds: Vec<_> = parts.iter().map(|part| part.kind).collect();
    let expected = [
        Kind::Message,
        Kind::Left,
        Kind::Right,
        Kind::Trace,
        Kind::Output,
    ];
    assert_eq!(kinds, expected);
    assert_eq!(
        part(&parts, Kind::Message),
        "assertion `left == right` failed: sum"
    );
    assert_eq!(part(&parts, Kind::Left), "[\n    4,\n]");
    assert_eq!(part(&parts, Kind::Trace), "src/lib.rs:13:25");
    assert_eq!(part(&parts, Kind::Output), "printed");
    let old = failed(Runner::Cargo, "thread 'a' panicked at 'boom', src/a.rs:3:5");
    assert_eq!(part(&old, Kind::Message), "boom");
    let returned = failed(Runner::Cargo, "printed\nError: \"no\"");
    assert_eq!(part(&returned, Kind::Message), "Error: \"no\"");
    assert_eq!(part(&returned, Kind::Output), "printed");
}

#[test]
fn a_failure_of_pytest_has_its_code_apart() {
    let text = "    def test_sub():\n>       assert 4 == 2\nE       assert 4 == 2\nE         \nE         more\n\ntests/test_calc.py:5: AssertionError\n--------- Captured stdout call ---------\nprinted";
    let parts = failed(Runner::Pytest, text);
    assert_eq!(
        part(&parts, Kind::Message),
        "    assert 4 == 2\n      \n      more"
    );
    assert_eq!(
        part(&parts, Kind::Trace),
        "tests/test_calc.py:5: AssertionError"
    );
    assert!(part(&parts, Kind::Code).starts_with("    def test_sub"));
    assert_eq!(part(&parts, Kind::Output), "Captured stdout call\nprinted");
}

#[test]
fn messages_of_go_are_told_from_what_was_printed() {
    let text = "hello\n    sub/a_test.go:6: got 4\n        want 2\nmore\n    sub/a_test.go:9: \n        \tError:      \tNot equal: \n        \t            \texpected: 1\n        \t            \tactual  : 2";
    let parts = failed(Runner::Go, text);
    assert_eq!(part(&parts, Kind::Output), "hello\nmore");
    assert!(part(&parts, Kind::Message).starts_with("sub/a_test.go:6: got 4\n        want 2"));
    assert_eq!(part(&parts, Kind::Expected), "1");
    assert_eq!(part(&parts, Kind::Actual), "2");
    let panic = "panic: boom\n\ngoroutine 1 [running]:\ntesting.f()\n\t/usr/go/src/testing/testing.go:9 +0x1\napp.g()\n\t/app/a_test.go:3 +0x2";
    let parts = failed(Runner::Go, panic);
    assert_eq!(part(&parts, Kind::Message), "panic: boom");
    let trace = parts
        .iter()
        .find(|part| part.kind == Kind::Trace)
        .expect("the calls");
    // A function goes with its place.
    assert_eq!(installed(&trace.lines), [true, true, true, false, false]);
}

#[test]
fn nothing_that_was_told_is_lost() {
    for runner in Runner::all() {
        let text = "one\n\n  two: 3\nlast";
        for status in [
            Status::Failed,
            Status::Errored,
            Status::Skipped,
            Status::Passed,
        ] {
            let parts = explain(runner, status, text);
            let lines = parts.iter().flat_map(|part| &part.lines);
            let lines = lines.filter(|line| !line.is_empty());
            assert_eq!(lines.count(), 3, "{runner:?} {status:?} {parts:?}");
        }
    }
}
