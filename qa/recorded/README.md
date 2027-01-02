# Recorded output of test runners

What real programs wrote, for the unit tests in `src/testing/`. Directories are replaced by `/app`.

- `cargo/`: cargo 1.101, a package with a library, a program, an integration test, a test target with its own `main`, and examples in its documentation. `run` is `cargo test --no-fail-fast`, `list` is `cargo test -- --list`, and `nocapture` is `cargo test --lib -- --nocapture --test-threads=1`.
- `go/`: Go 1.27. `run.out` is `go test -json ./...` and `plain.out` is `go test ./...` of the same three packages, of which one does not compile.
- `pytest/`: pytest 9.1. `run.out` is `pytest -vv -rfE --durations=0 --color=no`, and `uncaptured.out` is `pytest -v -s`.
- `phpunit/` and `codeception/` have their own notes.
