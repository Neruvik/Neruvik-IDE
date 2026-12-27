//! `qa/recorded/pytest` has what a real pytest wrote.

use super::*;
use crate::testing::explorer::List as Results;

fn exited() -> JobResult {
    JobResult::Exited(std::process::ExitStatus::default())
}

fn run(text: &str) -> (Results, Ending) {
    let mut reader = Box::new(Run::default());
    let letters: Vec<char> = text.chars().collect();
    let mut live = Vec::new();
    for piece in letters.chunks(11) {
        live.extend(reader.read(Stream::Output, &piece.iter().collect::<String>()));
    }
    let count = reader.count();
    let ending = reader.end(&exited());
    let mut list = Results::default();
    list.count = count;
    list.take(live);
    list.take(ending.found.clone());
    (list, ending)
}

#[test]
fn a_list_has_functions_with_their_values() {
    let mut reader = Box::new(List::default());
    let list = "tests/test_calc.py::test_add\ntests/test_calc.py::test_p[x y]\ntests/test_calc.py::test_p[a::b]\n\n3 tests collected in 0.01s\nsee http://x::y here\n";
    reader.read(Stream::Output, list);
    let found = reader.end(&exited()).found;
    let found: Vec<_> = found
        .iter()
        .map(|found| (found.id.as_str(), found.set.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            ("tests/test_calc.py::test_add", None),
            ("tests/test_calc.py::test_p", Some("[x y]")),
            ("tests/test_calc.py::test_p", Some("[a::b]")),
        ]
    );
}

#[test]
fn results_come_live_and_get_their_texts_and_times() {
    let (list, ending) = run(include_str!("../../../qa/recorded/pytest/run.out"));
    assert_eq!(ending.problem, None);
    assert_eq!(list.count, Some(9));
    let case = |name: &str| {
        let id = format!("tests/test_calc.py::{name}");
        list.case(&id).unwrap_or_else(|| panic!("{id}"))
    };
    for (name, status, text) in [
        ("test_add", Status::Passed, ""),
        ("test_sub", Status::Failed, "{'a': 1} == {'a': 2}"),
        ("TestC::test_sub", Status::Failed, "assert 4 == 2"),
        ("test_s", Status::Skipped, "later on"),
        ("test_x", Status::Skipped, ""),
        ("test_f", Status::Errored, "ValueError: no"),
        ("test_t", Status::Errored, "ValueError: late"),
    ] {
        let case = case(name);
        assert_eq!(case.status, status, "{name}");
        assert!(case.output.contains(text), "{name}: {}", case.output);
        assert!(case.time.is_some(), "{name}");
    }
    assert!(!case("test_sub").output.contains("assert 4 == 2"));
    assert!(case("test_add").time >= Some(Duration::from_millis(20)));
    let sets = &case("test_p").sets;
    assert_eq!(
        (sets[0].label.as_str(), sets[0].status),
        ("[x y]", Status::Failed)
    );
    assert!(sets[0].output.contains("assert 'x y' == 'b'"));
    assert_eq!(
        (sets[1].label.as_str(), sets[1].status),
        ("[b]", Status::Passed)
    );
}

#[test]
fn a_test_runs_from_its_name_to_its_result() {
    let mut reader = Run::default();
    let mut read = |text: &str| -> Vec<(String, Status)> {
        let found = reader.read(Stream::Output, text).into_iter();
        found.map(|found| (found.id, found.status)).collect()
    };
    let test = |status| [("a.py::test_a".to_owned(), status)];
    assert_eq!(
        read("collected 1 item\n\na.py::test_a "),
        test(Status::Running)
    );
    assert_eq!(read("PASS"), []);
    assert_eq!(read("ED [100%]\n"), test(Status::Passed));
    assert_eq!(read("a.py::test_b[x "), []);
}

#[test]
fn printed_text_can_stand_before_a_result() {
    let (list, _) = run(include_str!("../../../qa/recorded/pytest/uncaptured.out"));
    let status = |name: &str| {
        let case = list.case(&format!("tests/test_calc.py::{name}"));
        case.map(|case| case.status)
    };
    assert_eq!(status("test_add"), Some(Status::Passed));
    assert_eq!(status("test_sub"), Some(Status::Failed));
}

#[test]
fn workers_a_quiet_run_and_broken_files_are_read() {
    let (list, _) = run(
        "[gw0] [ 50%] PASSED tests/a.py::test_a \n[gw1] [100%] FAILED tests/a.py::test_b[1 2] \n",
    );
    assert_eq!(
        list.case("tests/a.py::test_a").map(|it| it.status),
        Some(Status::Passed)
    );
    assert_eq!(
        list.case("tests/a.py::test_b").map(|it| it.status),
        Some(Status::Failed)
    );
    // Without lines for tests the summary still names the failed ones.
    let (list, _) = run(
        "F.  [100%]\n=== short test summary info ===\nFAILED tests/a.py::test_b - assert 4 == 2\n1 failed in 0.1s\n",
    );
    assert_eq!(list.cases[0].output, "assert 4 == 2");
    let (list, ending) = run(
        "collected 0 items / 1 error\n\n=== ERRORS ===\n___ ERROR collecting tests/a.py ___\nE   SyntaxError: x\n=== short test summary info ===\nERROR tests/a.py\n",
    );
    assert_eq!(list.cases, []);
    let problem = ending.problem.expect("a file is broken");
    assert!(problem.contains("SyntaxError: x"), "{problem}");
}

#[test]
fn inherited_tests_and_chosen_counts_are_read() {
    let line = "tests/a.py::TestB::test_c <- tests/base.py PASSED [ 50%]";
    assert_eq!(
        named(line),
        Some(("tests/a.py::TestB::test_c", "PASSED [ 50%]"))
    );
    let (list, _) = run("collected 9 items / 2 deselected / 7 selected\n");
    assert_eq!(list.count, Some(7));
    // A test whose program died while it ran.
    let (list, _) = run("tests/a.py::test_a ");
    assert_eq!(list.cases[0].status, Status::Errored);
}

fn follow(root: &Path, line: &str, picks: &[Pick]) -> Option<String> {
    let words = crate::runs::split_args(line).expect("a command");
    let command = Call {
        program: words[0].clone(),
        args: words[1..].to_vec(),
    };
    let project = Project {
        root: root.to_path_buf(),
        ..Project::default()
    };
    let calls = Pytest.follow(&project, &command, picks)?;
    Some(format!("{} {}", calls[0].program, calls[0].args.join(" ")))
}

#[test]
fn a_command_gets_only_the_names_of_its_tests() -> std::io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for (line, expected) in [
        ("pytest", "pytest -v"),
        ("python -m pytest -x tests", "python -m pytest -v -x tests"),
        ("python3.13 -m pytest -q", "python3.13 -m pytest -vv -q"),
        ("uv run pytest -v", "uv run pytest -v"),
        (
            "poetry run python -m pytest -k a",
            "poetry run python -m pytest -v -k a",
        ),
        (".venv/bin/pytest -ra", ".venv/bin/pytest -v -ra"),
    ] {
        assert_eq!(follow(root, line, &[]).as_deref(), Some(expected), "{line}");
    }
    for line in [
        "python manage.py test",
        "python -m unittest",
        "pytest --collect-only",
        "uv sync",
        "tox",
        "python",
    ] {
        assert_eq!(follow(root, line, &[]), None, "{line}");
    }
    std::fs::write(root.join("pytest.ini"), "[pytest]\naddopts = -q -ra\n")?;
    std::fs::create_dir(root.join("tests"))?;
    assert_eq!(follow(root, "pytest", &[]).as_deref(), Some("pytest -vv"));
    // Chosen tests take the place of those that were named, and options keep their values.
    let pick = Pick {
        set: Some("[x y]".into()),
        ..Pick::whole("tests/a.py::test_a")
    };
    assert_eq!(
        follow(root, "pytest -x tests --rootdir tests -v -v", &[pick]).as_deref(),
        Some("pytest -x --rootdir tests -v -v tests/a.py::test_a[x y]")
    );
    Ok(())
}
