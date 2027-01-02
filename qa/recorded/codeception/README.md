# Recorded output of Codeception

What the script that Neruvik gives `php -r` (`src/testing/codeception/neruvik.php`) and Codeception itself wrote to their standard output (`.out`) and standard error (`.err`), for `src/testing/codeception/tests.rs`. The number at the end of a name is the major version of Codeception: 4.2.2 (with PHPUnit 9.6.39 and `behat/gherkin` 4.9.0) and 5.4.0, both with PHP 8.4 from `php:8.4-cli-alpine`. `more/composer-*.json` are the packages that were installed. Version 4.2.2 cannot run feature files with a newer `behat/gherkin`.

- `list`: the arguments `vendor/autoload.php list vendor/bin/codecept`.
- `run`: `vendor/autoload.php run vendor/bin/codecept ""`, which runs all suites of `project`.
- `exit`, `fatal`: the same for `Unit ExitTest.php` and `Unit FatalTest.php`, with that file of `more` in `tests/Unit`. In one a test calls `exit(0)`, in the other one runs out of memory.
- `broken`: a list with `more/BrokenTest.php`, which PHP cannot read, in `tests/Unit`.

`project` has Cest, Cept, PHPUnit-style and Gherkin tests with data sets, one that runs only in an environment, and `OldCdest.php`, which neither version loads. The actions of the testers in `tests/Support/_generated` are made by `codecept build`. With `vendor` from Composer it is also the project of the ignored test `every_codeception_runs_exactly_the_chosen_tests`.

PHP writes warnings of its own to these streams too, so the lines beside the messages differ between systems.
