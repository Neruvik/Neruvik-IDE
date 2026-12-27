<?php
// Neruvik gives this to `php -r`, so nothing has to exist where the tests run.
// Arguments: the autoload file of Composer, a mode and the program of Codeception. The mode
// `list` lists the tests. `run` takes what to run (empty for all suites) and, when only one file
// is meant, `file:filter`. `follow` takes the arguments of a run configuration as they are.
// Names from the project come only as arguments.

// What tells a test: where it is (a class and method, or a file), its data set and its file.
function neruvik_test($test, $root)
{
    $file = method_exists($test, 'getFileName') ? $test->getFileName() : (new \ReflectionClass($test))->getFileName();
    $file = (string) realpath($file[0] === '/' || preg_match('#^[A-Za-z]:#', $file) ? $file : getcwd() . '/' . $file);
    $root = (string) realpath($root);
    $local = str_replace('\\', '/', $root !== '' && strpos($file, $root) === 0 ? ltrim(substr($file, strlen($root)), '/\\') : basename($file));
    $set = null;
    if ($test instanceof \Codeception\Test\Gherkin) {
        $property = new \ReflectionProperty($test, 'scenarioNode');
        PHP_VERSION_ID < 80100 && $property->setAccessible(true);
        $line = $property->getValue($test)->getLine();
        $title = $test->getScenarioTitle();
        $row = file($file)[$line - 1] ?? '';
        // A row of the examples of an outline is a data set of it.
        if (strpos(ltrim($row), '|') === 0 && ($at = strrpos($title, ' | ')) !== false) {
            $set = substr($title, $at + 1);
            $title = substr($title, 0, $at);
        }
        return ['id' => "$local:$title", 'set' => $set, 'file' => $file];
    }
    if ($test instanceof \Codeception\Test\Cept) {
        return ['id' => $local, 'set' => null, 'file' => $file];
    }
    if ($test instanceof \Codeception\Test\Cest) {
        $class = get_class(method_exists($test, 'getTestInstance') ? $test->getTestInstance() : $test->getTestClass());
        $method = $test->getTestMethod();
        $key = $test->getMetadata()->getIndex();
    } else {
        $case = method_exists($test, 'getTestCase') ? $test->getTestCase() : $test;
        if (!$case instanceof \PHPUnit\Framework\TestCase) {
            $signature = \Codeception\Test\Descriptor::getTestSignature($test);
            return ['id' => "$local:$signature", 'set' => null, 'file' => $file];
        }
        $class = get_class($case);
        $method = method_exists($case, 'name') ? $case->name() : $case->getName(false);
        $key = $case->dataName();
        $key = $key === '' ? null : $key;
    }
    if ($key !== null) {
        $set = is_int($key) ? "#$key" : "\"$key\"";
    }
    return ['id' => "$class:$method", 'set' => $set, 'file' => $file];
}

function neruvik_suites()
{
    $all = array_values(\Codeception\Configuration::suites());
    // `run` takes several suites with commas, and reads a colon as the start of a filter.
    return array_values(array_filter($all, function ($suite) {
        return strpbrk($suite, ',:*') === false;
    }));
}

function neruvik_list()
{
    // Actions of an actor that were never built must not stop the list, which writes nothing.
    spl_autoload_register(function ($class) {
        if (preg_match('/^((?:\w+\\\\)*_generated)\\\\(\w+Actions)$/', $class, $name)) {
            eval("namespace {$name[1]}; trait {$name[2]} {}");
        }
    });
    $list = ['tests' => [], 'suites' => [], 'problems' => [], 'environments' => [], 'unloaded' => [], 'skipped_suites' => []];
    $config = \Codeception\Configuration::config();
    $list['suites'] = neruvik_suites();
    $list['skipped_suites'] = array_values(array_diff(\Codeception\Configuration::suites(), $list['suites']));
    $list['includes'] = array_values($config['include'] ?? []);
    foreach ($list['suites'] as $suite) {
        try {
            $settings = \Codeception\Configuration::suiteSettings($suite, $config);
            $files = [];
            $inside = new \RecursiveIteratorIterator(new \RecursiveDirectoryIterator($settings['path'], \FilesystemIterator::SKIP_DOTS | \FilesystemIterator::FOLLOW_SYMLINKS));
            foreach ($inside as $file) {
                $files[] = $file->getPathname();
            }
            sort($files);
        } catch (\Throwable $e) {
            $list['problems'][] = "$suite: {$e->getMessage()}";
            continue;
        }
        foreach ($files as $file) {
            try {
                $loader = new \Codeception\Test\Loader($settings);
                $loader->loadTest($file);
                $tests = $loader->getTests();
            } catch (\Throwable $e) {
                if (preg_match('/Cdest\.php$/', $file)) {
                    $list['unloaded'][] = $file;
                } elseif (strpos($e->getMessage(), 'Test format not supported') === false) {
                    $list['problems'][] = "$file: {$e->getMessage()}";
                }
                continue;
            }
            while ($tests) {
                $test = array_shift($tests);
                if ($test instanceof \PHPUnit\Framework\TestSuite) {
                    $tests = array_merge($test->tests(), $tests);
                    continue;
                }
                $told = neruvik_test($test, $settings['path']) + ['suite' => $suite];
                $environments = method_exists($test, 'getMetadata') ? $test->getMetadata()->getEnv() : [];
                if ($test instanceof \Codeception\Test\Cest) {
                    // Codeception 4 reads the attribute only when a suite takes the test.
                    [$class, $method] = explode(':', $told['id'], 2);
                    $environments = $environments ?: \Codeception\Util\Annotation::forMethod($class, $method)->fetchAll('env');
                }
                if ($environments) {
                    $list['environments'][] = "$suite: {$told['id']}";
                } else {
                    $list['tests'][] = $told;
                }
            }
        }
    }
    return $list;
}

function neruvik_value($value)
{
    return strtr((string) $value, ['|' => '||', "'" => "|'", "\n" => '|n', "\r" => '|r', '[' => '|[', ']' => '|]']);
}

function neruvik_say($name, array $values = [])
{
    static $errors;
    $errors = $errors ?: fopen('php://stderr', 'w');
    $text = "##teamcity[$name";
    foreach ($values + ['flowId' => getmypid()] as $key => $value) {
        $text .= " $key='" . neruvik_value($value) . "'";
    }
    fwrite($errors, "\n$text]\n");
}

// Where something was thrown, without the frames of installed packages.
function neruvik_trace(\Throwable $thrown)
{
    $places = [];
    $frames = array_merge([['file' => $thrown->getFile(), 'line' => $thrown->getLine()]], $thrown->getTrace());
    foreach ($frames as $frame) {
        $file = $frame['file'] ?? '';
        if ($file !== '' && !preg_match('#[/\\\\]vendor[/\\\\]|^phar:|Standard input code|Command line code|[/\\\\]_generated[/\\\\]|eval\(\)\'d#', $file)) {
            $places["$file:{$frame['line']}"] = true;
        }
    }
    return implode("\n", array_keys($places));
}

function neruvik_reporter()
{
    class NeruvikReport extends \Codeception\Extension
    {
        public static $events = [
            'suite.before' => 'suite',
            'test.start' => 'start',
            'test.fail' => ['failed', -1000],
            'test.error' => ['errored', -1000],
            'test.warning' => ['warned', -1000],
            'test.useless' => ['useless', -1000],
            'test.skipped' => ['skipped', -1000],
            'test.incomplete' => ['incomplete', -1000],
            'test.end' => ['end', -1000],
            'result.print.after' => 'done',
        ];
        private $suite = '';
        private $path = '';
        private $current;
        private $scratch;
        private $kept = false;

        public function _initialize(): void
        {
            // Codeception makes one for the run and one more for every suite.
            static $made = false;
            if ($made) {
                return;
            }
            $made = true;
            if (defined('NERUVIK_FOLLOWS')) {
                // The reports of a run configuration go where the project wants them.
                neruvik_say('testSuiteStarted', ['name' => 'run']);
                return;
            }
            // A run that was killed left its directory. Only empty ones that are a day old go.
            foreach (glob(sys_get_temp_dir() . '/neruvik-codeception-*', GLOB_ONLYDIR) ?: [] as $old) {
                filemtime($old) < time() - 86400 && @rmdir($old);
            }
            // What a run writes, such as the list of failed tests, stays out of the project.
            $this->scratch = sys_get_temp_dir() . '/neruvik-codeception-' . bin2hex(random_bytes(6));
            if (@mkdir($this->scratch, 0700)) {
                \Codeception\Configuration::append(['paths' => ['output' => $this->scratch]]);
                register_shutdown_function(function () {
                    if (!$this->kept) {
                        array_map('unlink', array_filter(glob($this->scratch . '/*') ?: [], 'is_file'));
                        @rmdir($this->scratch);
                    }
                });
            }
            neruvik_say('testSuiteStarted', ['name' => 'run']);
        }

        public function suite($event)
        {
            $settings = $event->getSettings();
            $name = $event->getSuite()->getBaseName();
            $space = $settings['namespace'] ?? '';
            $this->suite = $space !== '' && strpos($name, "$space.") === 0 ? substr($name, strlen($space) + 1) : $name;
            $this->path = $settings['path'];
        }

        public function start($event)
        {
            $test = neruvik_test($event->getTest(), $this->path);
            $this->current = $test['id'] . ($test['set'] === null ? '' : "\t{$test['set']}");
            neruvik_say('testStarted', [
                'name' => $this->current,
                'locationHint' => "php_qn://{$test['file']}::\\{$this->suite}::{$this->current}",
            ]);
        }

        private function tell($event, $message, $kind, $details = '')
        {
            $this->current === null && $this->start($event);
            neruvik_say($message, ['name' => $this->current, 'kind' => $kind, 'message' => $details]);
        }

        private function fault($event, $kind)
        {
            $thrown = $event->getFail();
            $text = $thrown->getMessage();
            if (method_exists($thrown, 'getComparisonFailure') && $thrown->getComparisonFailure()) {
                $text .= "\n" . trim($thrown->getComparisonFailure()->getDiff());
            }
            if ($kind === 'error') {
                $class = method_exists($thrown, 'getClassName') ? $thrown->getClassName() : get_class($thrown);
                $text = "$class: $text";
            }
            $this->tell($event, 'testFailed', $kind, "$text\n\n" . neruvik_trace($thrown));
        }

        public function failed($event)
        {
            $this->fault($event, 'failure');
        }

        public function errored($event)
        {
            $this->fault($event, 'error');
        }

        public function warned($event)
        {
            $this->fault($event, 'warning');
        }

        public function useless($event)
        {
            $this->tell($event, 'testFailed', 'risky', $event->getFail()->getMessage());
        }

        public function skipped($event)
        {
            $this->tell($event, 'testIgnored', 'skipped', $event->getFail()->getMessage());
        }

        public function incomplete($event)
        {
            $this->tell($event, 'testIgnored', 'incomplete', $event->getFail()->getMessage());
        }

        public function end($event)
        {
            $this->current === null && $this->start($event);
            $test = $event->getTest();
            $reports = method_exists($test, 'getMetadata') ? $test->getMetadata()->getReports() : [];
            $this->kept = $this->kept || $reports;
            foreach ($reports as $type => $report) {
                if (is_string($report)) {
                    neruvik_say('testStdOut', ['name' => $this->current, 'out' => "$type: $report"]);
                }
            }
            // In milliseconds, as others tell it.
            neruvik_say('testFinished', ['name' => $this->current, 'duration' => round($event->getTime() * 1000, 3)]);
            $this->current = null;
        }

        public function done()
        {
            neruvik_say('testSuiteFinished', ['name' => 'run']);
        }
    }
    class_alias(NeruvikReport::class, 'Codeception\\Extension\\NeruvikReport');
}

(function (array $args) {
    $autoload = (string) array_shift($args);
    $mode = array_shift($args);
    $program = (string) array_shift($args);
    if (!is_file($program) || !is_file($autoload)) {
        fwrite(STDERR, "##neruvik-missing\n");
        exit(1);
    }
    if ($mode === 'list') {
        require $autoload;
        // What `codecept` itself loads first, so that old versions get their PHPUnit.
        $own = dirname($autoload) . '/codeception/codeception/autoload.php';
        is_file($own) && require_once $own;
        try {
            $list = neruvik_list();
        } catch (\Throwable $e) {
            $list = ['error' => $e->getMessage()];
        }
        // A person reads these; where the project is in a target does not matter to them.
        foreach (['problems', 'unloaded'] as $told) {
            isset($list[$told]) && $list[$told] = str_replace(getcwd() . DIRECTORY_SEPARATOR, '', $list[$told]);
        }
        $list['version'] = \Codeception\Codecept::VERSION;
        echo "\n##neruvik-list\n", json_encode($list, JSON_INVALID_UTF8_SUBSTITUTE), "\n##neruvik-end\n";
        return;
    }
    spl_autoload_register(function ($class) {
        $class === 'Codeception\\Extension\\NeruvikReport' && neruvik_reporter();
    });
    if ($mode === 'follow') {
        define('NERUVIK_FOLLOWS', true);
        $run = array_search('run', $args, true);
        array_splice($args, $run === false ? 0 : $run + 1, 0, ['--ext', 'NeruvikReport']);
        $_SERVER['argv'] = $GLOBALS['argv'] = array_merge([$program], $args);
        $_SERVER['argc'] = $GLOBALS['argc'] = count($GLOBALS['argv']);
        require $program;
        return;
    }
    [$what, $file] = [(string) ($args[0] ?? ''), (string) ($args[1] ?? '')];
    if ($what === '') {
        require_once $autoload;
        \Codeception\Configuration::config();
        $what = implode(',', neruvik_suites());
        // Without a suite of its own, `run` would run the included configurations.
        if ($what === '') {
            neruvik_say('testSuiteStarted', ['name' => 'run']);
            neruvik_say('testSuiteFinished', ['name' => 'run']);
            return;
        }
    }
    $argv = [$program, 'run', '--no-colors', '--no-ansi', '--ext', 'NeruvikReport', '--', $what];
    if ($file !== '') {
        $argv[] = $file;
    }
    $_SERVER['argv'] = $GLOBALS['argv'] = $argv;
    $_SERVER['argc'] = $GLOBALS['argc'] = count($argv);
    require $program;
})(array_slice($argv, 1));
