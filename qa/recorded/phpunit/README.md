# Recorded output of PHPUnit

What PHPUnit wrote to its standard output (`.out`) and standard error (`.err`), for `src/testing/phpunit/tests.rs`. The number at the end of a name is the major version: 9.6.39, 10.5.67, 11.5.58, 12.5.51 and 13.5.6, all with PHP 8.4 from `php:8.4-cli-alpine`.

- `list`: `--list-tests-xml php://stdout`.
- `run`, `exit`, `fatal`, `badset`, `prep`: `--teamcity --log-junit php://stderr --colors=never --do-not-cache-result`, since version 11 with `--log-events-text php://stderr`. Version 13 has `--do-not-record-test-run-history` in place of the last option.

`run` has tests that pass, fail, break, are skipped, incomplete or risky and have awkward data sets, and a class whose `setUpBeforeClass` throws. In `exit` a test calls `exit(0)`, in `fatal` one runs out of memory, and in `badset` a data provider throws. In `prep` classes and tests are skipped or fail before or after they run.

`project` has the tests: `tests` with `ShapeTest` and `SetupTest` of `more` for `list` and `run`, `prep`, and the other files of `more` one by one. With `tests` alone and each version installed by Composer it is also the project of the ignored test `every_phpunit_runs_exactly_the_chosen_tests`.
