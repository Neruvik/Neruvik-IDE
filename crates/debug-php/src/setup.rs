//! The page of PHP in the settings of a project: whether PHP has Xdebug, how it is set up, and
//! the lines that set it right.
//!
//! `php.ini` is never changed. The lines go to a file of their own beside the others that PHP
//! reads after it, and PHP itself writes it, as it does everything here: it is there in a
//! container too, where not much else has to be.

use crate::adapter;
use neruvik_plugin_sdk::debuggers::setup::{
    Change, Check, Field, FieldKind, Inside, Level, Notice, Report, Setup, SetupReply,
    SetupRequest, Step, Steps,
};
use neruvik_plugin_sdk::targets::{Command, Os, Outcome, Probe};
use rust_i18n::t;
use std::collections::BTreeMap;

/// PHP as it is without settings, and what is around it. Xdebug is not loaded.
const PLACE: &str = "place";
/// PHP with its settings.
const SETTINGS: &str = "settings";
/// PHP that is told to load Xdebug.
const LOADED: &str = "loaded";

/// Before each line of an answer: PHP can print warnings first.
const MARK: &str = "neruvik:";
/// In a container, the computer that runs it.
const HOST: &str = "host.docker.internal";
const MODE: &str = "xdebug.mode";
const START: &str = "xdebug.start_with_request";
const CLIENT_HOST: &str = "xdebug.client_host";
const CLIENT_PORT: &str = "xdebug.client_port";
const TRIGGER_VALUE: &str = "xdebug.trigger_value";

const ASK_PLACE: &str = "
$say = function ($name, $value) { echo PHP_EOL, 'neruvik:', $name, '=', $value; };
$read = function ($path) { return (string) @file_get_contents($path); };
$say('php', PHP_VERSION);
$say('mode', getenv('XDEBUG_MODE'));
$say('config', getenv('XDEBUG_CONFIG'));
$say('client', strtok((string) getenv('SSH_CONNECTION'), ' '));
$say('container', @is_file('/.dockerenv') || @is_file('/run/.containerenv'));
$say('wsl', stripos($read('/proc/version'), 'microsoft') !== false);
$say('first', trim($read('/proc/1/comm')));
$say('image', @is_file('/usr/local/bin/docker-php-ext-enable'));
preg_match_all('/^ID(?:_LIKE)?=(.*)$/m', $read('/etc/os-release'), $ids);
$say('system', str_replace(chr(34), '', implode(' ', $ids[1])));
if (preg_match('/^\\S+\\s+00000000\\s+([0-9A-F]{8})/m', $read('/proc/net/route'), $way)) {
    $say('gateway', implode('.', array_reverse(array_map('hexdec', str_split($way[1], 2)))));
}
if (@is_file('/.dockerenv') || @is_file('/run/.containerenv')) {
    $say('host', gethostbyname('host.docker.internal') !== 'host.docker.internal');
}
";

/// The file is the last one that PHP reads, as it takes them by name: otherwise the settings of
/// another one could win.
const ASK_SETTINGS: &str = "
$say = function ($name, $value) { echo PHP_EOL, 'neruvik:', $name, '=', $value; };
$say('xdebug', phpversion('xdebug'));
foreach (['mode', 'start_with_request', 'client_host', 'client_port', 'trigger_value',
    'discover_client_host'] as $name) {
    $say('xdebug.' . $name, ini_get('xdebug.' . $name));
}
$list = getenv('PHP_INI_SCAN_DIR');
$list = $list === false ? [PHP_CONFIG_FILE_SCAN_DIR] : explode(PATH_SEPARATOR, $list);
foreach ($list as $directory) {
    $directory = $directory === '' ? PHP_CONFIG_FILE_SCAN_DIR : $directory;
    if ($directory !== '' && @is_dir($directory)) {
        $file = $directory . DIRECTORY_SEPARATOR . 'zz-neruvik.ini';
        $say('file', $file);
        $say('there', is_file($file));
        $say('writable', is_writable(is_file($file) ? $file : $directory));
    }
}
";

const ASK_LOADED: &str = "echo PHP_EOL, 'neruvik:xdebug=', phpversion('xdebug');";

/// Puts a text into a file, or says why not.
const WRITE: &str = "
if (@file_put_contents($argv[1], $argv[2]) === false) {
    $error = error_get_last();
    fwrite(STDERR, $error ? $error['message'] : $argv[1]);
    exit(1);
}
";

/// What the page has.
pub(crate) fn page(locale: &str) -> Setup {
    let field = |kind, hint: &str, example: &str| Field {
        kind,
        hint: hint.into(),
        example: example.into(),
    };
    let port = t!("debugger.php.setup.port", locale = locale);
    let key = t!("debugger.php.setup.key", locale = locale);
    let address = t!("debugger.php.setup.address", locale = locale);
    Setup {
        name: "Xdebug".into(),
        fields: vec![
            field(FieldKind::Port, &port, &adapter::PORT.to_string()),
            field(FieldKind::Key, &key, ""),
            field(FieldKind::Address, &address, "http://localhost:8080"),
        ],
        targets: true,
    }
}

/// What PHP answered, by name.
struct Answers(BTreeMap<String, String>);

impl Answers {
    fn read(outcome: &Outcome) -> Self {
        let Outcome::Exited { stdout, .. } = outcome else {
            return Self(BTreeMap::new());
        };
        let lines = stdout.lines().filter_map(|line| {
            let (name, value) = line.strip_prefix(MARK)?.split_once('=')?;
            Some((name.to_owned(), value.trim().to_owned()))
        });
        Self(lines.collect())
    }

    fn get(&self, name: &str) -> &str {
        self.0.get(name).map_or("", String::as_str)
    }

    fn is(&self, name: &str) -> bool {
        self.get(name) == "1"
    }
}

/// Where PHP is, as seen from Neruvik.
#[derive(Clone, Copy, PartialEq)]
enum Where {
    Here,
    Container,
    Wsl,
    Remote,
}

/// All that is known about a PHP.
struct Look<'a> {
    request: &'a SetupRequest,
    place: Answers,
    settings: Answers,
    at: Where,
    /// Xdebug is there, but nothing loads it.
    idle: bool,
    /// The version of Xdebug.
    xdebug: String,
}

/// A setting that is not right.
struct Wrong {
    level: Level,
    note: String,
}

pub(crate) fn setup(request: &SetupRequest) -> SetupReply {
    let outcomes = [PLACE, SETTINGS, LOADED].map(|probe| request.result(probe));
    let [Some(place), Some(settings), Some(loaded)] = outcomes else {
        return SetupReply::Probes { probes: probes() };
    };
    let locale = &request.locale;
    let broken = |value: String, missing: String| {
        let check = Check {
            name: "PHP".into(),
            value,
            level: Level::Wrong,
            note: String::new(),
        };
        SetupReply::Report(Box::new(Report {
            checks: vec![check],
            missing,
            ..Report::default()
        }))
    };
    let message = match place {
        Outcome::NotFound => {
            let value = t!("debugger.setup.not_found", locale = locale).into_owned();
            let missing = t!("debugger.setup.missing", locale = locale, name = "PHP");
            return broken(value, missing.into_owned());
        }
        Outcome::TimedOut => t!("debugger.error.php_silent", locale = locale).into_owned(),
        Outcome::Failed { message } => message.clone(),
        Outcome::Exited { stderr, .. } => stderr.chars().take(500).collect(),
    };
    let place = Answers::read(place);
    if place.get("php").is_empty() {
        return broken(message, String::new());
    }
    let (settings, loaded) = (Answers::read(settings), Answers::read(loaded));
    let own = settings.get("xdebug");
    let idle = own.is_empty() && !loaded.get("xdebug").is_empty();
    let xdebug = if idle { loaded.get("xdebug") } else { own }.to_owned();
    let at = match &request.target {
        None => Where::Here,
        Some(_) if place.is("container") => Where::Container,
        Some(_) if place.is("wsl") => Where::Wsl,
        Some(_) => Where::Remote,
    };
    let look = Look {
        request,
        place,
        settings,
        at,
        idle,
        xdebug,
    };
    SetupReply::Report(Box::new(look.report()))
}

/// None of them may reach a debugger: one that is turned on would connect.
fn probes() -> Vec<Probe> {
    let ask = |id: &str, args: &[&str], code: &str| {
        let command = Command::new("php").args(args.iter().copied());
        Probe::new(id, command.args(["-r", code]))
    };
    let mut probes = vec![
        ask(PLACE, &["-n"], ASK_PLACE),
        ask(SETTINGS, &[], ASK_SETTINGS),
        ask(LOADED, &adapter::LOAD, ASK_LOADED),
    ];
    for probe in &mut probes[1..] {
        let command = std::mem::take(&mut probe.command);
        probe.command = command.variable("XDEBUG_MODE", "off");
    }
    probes
}

/// As `php.ini` has it: PHP gives `yes` and `no` as numbers.
fn spelled(value: &str) -> &str {
    match value {
        "1" => "yes",
        "" | "0" => "no",
        other => other,
    }
}

fn is_this_computer(host: &str) -> bool {
    host == "localhost" || host == "::1" || host.starts_with("127.")
}

/// The major and the minor number of a version.
fn numbers(version: &str) -> (u32, u32) {
    let mut numbers = version.split('.').map(|part| part.parse().unwrap_or(0));
    let major = numbers.next().unwrap_or(0);
    (major, numbers.next().unwrap_or(0))
}

impl Look<'_> {
    fn locale(&self) -> &str {
        &self.request.locale
    }

    fn report(&self) -> Report {
        let locale = self.locale();
        let version = self.place.get("php");
        let check = |name: &str, value: &str, wrong: Option<Wrong>| {
            let (level, note) = wrong.map_or_else(Default::default, |it| (it.level, it.note));
            Check {
                name: name.into(),
                value: value.into(),
                level,
                note,
            }
        };
        let wrong = |note: String| {
            Some(Wrong {
                level: Level::Wrong,
                note,
            })
        };
        // The first version with Xdebug 3.
        let old = (numbers(version) < (7, 2))
            .then(|| t!("debugger.php.setup.old_php", locale = locale).into_owned());
        let mut checks = vec![check("PHP", version, old.clone().and_then(wrong))];
        if self.xdebug.is_empty() {
            let value = t!("debugger.setup.not_there", locale = locale);
            let note = t!("debugger.php.setup.no_xdebug", locale = locale).into_owned();
            checks.push(check("Xdebug", &value, wrong(note)));
            let missing = t!("debugger.setup.missing", locale = locale, name = "Xdebug");
            return Report {
                checks,
                missing: missing.into_owned(),
                change: None,
                steps: old.is_none().then(|| self.steps()),
            };
        }
        if numbers(&self.xdebug).0 < 3 {
            let note = t!("debugger.php.setup.old_xdebug", locale = locale).into_owned();
            checks.push(check("Xdebug", &self.xdebug, wrong(note)));
            return Report {
                checks,
                ..Report::default()
            };
        }
        let idle = self
            .idle
            .then(|| t!("debugger.php.setup.idle", locale = locale));
        let idle = idle.and_then(|note| wrong(note.into_owned()));
        checks.push(check("Xdebug", &self.xdebug, idle));
        if self.idle {
            return Report {
                checks,
                change: Some(self.change()),
                ..Report::default()
            };
        }
        // What the environment says is not for a file to change.
        let mut fixable = false;
        let (mode, by_variable) = self.mode();
        let bad = self.wrong_mode(mode, by_variable);
        fixable |= bad.is_some() && !by_variable;
        checks.push(check(MODE, mode, bad));
        let start = spelled(self.settings.get(START));
        let bad = self.wrong_start(start);
        fixable |= bad.is_some();
        checks.push(check(START, start, bad));
        let (host, by_variable) = self.value(CLIENT_HOST, "client_host");
        let bad = self.wrong_host(host);
        fixable |= bad.is_some() && !by_variable;
        checks.push(check(CLIENT_HOST, host, bad));
        let (port, by_variable) = self.value(CLIENT_PORT, "client_port");
        let bad = self.wrong_port(port);
        fixable |= bad.is_some() && !by_variable;
        checks.push(check(CLIENT_PORT, port, bad));
        let secret = self.settings.get(TRIGGER_VALUE);
        if !secret.is_empty() {
            let mut known = secret.split(',').map(str::trim);
            let fits = known.any(|it| it == self.request.key);
            let note = t!("debugger.php.setup.trigger_value", locale = locale);
            let bad = (!fits).then(|| note.into_owned()).and_then(wrong);
            checks.push(check(TRIGGER_VALUE, secret, bad));
        }
        Report {
            checks,
            change: fixable.then(|| self.change()),
            ..Report::default()
        }
    }

    /// The mode that counts, and whether it is from the environment.
    fn mode(&self) -> (&str, bool) {
        match self.place.get("mode") {
            "" => (self.settings.get(MODE), false),
            own => (own, true),
        }
    }

    /// A setting that `XDEBUG_CONFIG` can replace, and whether it does.
    fn value(&self, setting: &str, name: &str) -> (&str, bool) {
        let pairs = self.place.get("config").split_whitespace();
        let mut own = pairs.filter_map(|pair| pair.split_once('='));
        own.find(|(key, _)| *key == name).map_or_else(
            || (self.settings.get(setting), false),
            |(_, own)| (own, true),
        )
    }

    fn wrong_mode(&self, mode: &str, by_variable: bool) -> Option<Wrong> {
        if mode.split(',').any(|one| one.trim() == "debug") {
            return None;
        }
        let locale = self.locale();
        let note = if by_variable {
            t!("debugger.php.setup.mode_variable", locale = locale)
        } else {
            t!("debugger.setup.needed", locale = locale, value = "debug")
        };
        Some(Wrong {
            level: Level::Wrong,
            note: note.into_owned(),
        })
    }

    fn wrong_start(&self, start: &str) -> Option<Wrong> {
        let locale = self.locale();
        match start {
            // In the mode for debugging, `default` is `trigger`.
            "trigger" | "default" => None,
            "yes" => Some(Wrong {
                level: Level::Limited,
                note: t!("debugger.php.setup.start_yes", locale = locale).into_owned(),
            }),
            _ => Some(Wrong {
                level: Level::Wrong,
                note: t!("debugger.setup.needed", locale = locale, value = "trigger").into_owned(),
            }),
        }
    }

    /// What PHP calls the computer with Neruvik, as far as it can be told from there.
    fn wanted_host(&self) -> String {
        let found = match self.at {
            Where::Here => "127.0.0.1",
            Where::Container if self.place.is("host") => HOST,
            Where::Container | Where::Wsl => self.place.get("gateway"),
            Where::Remote => self.place.get("client"),
        };
        match (found, self.at) {
            ("", Where::Container) => HOST.into(),
            (found, _) => found.into(),
        }
    }

    fn wrong_host(&self, host: &str) -> Option<Wrong> {
        // Xdebug then asks the request who sent it.
        if self.settings.is("xdebug.discover_client_host") {
            return None;
        }
        let (locale, wanted) = (self.locale(), self.wanted_host());
        let here = is_this_computer(host);
        let (level, note) = match self.at {
            Where::Here if here => return None,
            Where::Here => (
                Level::Limited,
                t!(
                    "debugger.php.setup.host_here",
                    locale = locale,
                    host = wanted
                ),
            ),
            Where::Container if here => (
                Level::Wrong,
                t!(
                    "debugger.php.setup.host_container",
                    locale = locale,
                    host = wanted
                ),
            ),
            Where::Container if host == HOST && !self.place.is("host") => (
                Level::Wrong,
                t!(
                    "debugger.php.setup.host_unknown",
                    locale = locale,
                    host = wanted
                ),
            ),
            // With a mirrored network it is right.
            Where::Wsl if here => (
                Level::Limited,
                t!(
                    "debugger.php.setup.host_wsl",
                    locale = locale,
                    host = wanted
                ),
            ),
            Where::Remote if here => (
                Level::Wrong,
                t!(
                    "debugger.php.setup.host_remote",
                    locale = locale,
                    host = wanted
                ),
            ),
            Where::Container | Where::Wsl | Where::Remote => return None,
        };
        Some(Wrong {
            level,
            note: note.into_owned(),
        })
    }

    fn wrong_port(&self, port: &str) -> Option<Wrong> {
        let wanted = self.port().to_string();
        let note = || {
            let locale = self.locale();
            t!(
                "debugger.php.setup.other_port",
                locale = locale,
                port = wanted
            )
            .into_owned()
        };
        (port != wanted).then(|| Wrong {
            level: Level::Wrong,
            note: note(),
        })
    }

    fn port(&self) -> u16 {
        self.request.port.unwrap_or(adapter::PORT)
    }

    /// The lines of the file. It has all that is needed, as it takes the place of the one before.
    fn lines(&self) -> String {
        let locale = self.locale();
        let mut lines = vec![format!(
            "; {}",
            t!("debugger.php.setup.written", locale = locale)
        )];
        let mut set = |name: &str, value: &str| lines.push(format!("{name} = {value}"));
        if self.idle {
            set("zend_extension", "xdebug");
        }
        let modes = self.settings.get(MODE).split(',').map(str::trim);
        let mut modes: Vec<&str> = modes.filter(|mode| !matches!(*mode, "" | "off")).collect();
        if !modes.contains(&"debug") {
            modes.push("debug");
        }
        set(MODE, &modes.join(","));
        set(START, "trigger");
        let (host, _) = self.value(CLIENT_HOST, "client_host");
        let wanted = if !host.is_empty() && self.wrong_host(host).is_none() {
            host.to_owned()
        } else {
            self.wanted_host()
        };
        if !wanted.is_empty() {
            set(CLIENT_HOST, &wanted);
        }
        set(CLIENT_PORT, &self.port().to_string());
        lines.push(String::new());
        lines.join("\n")
    }

    /// Whether the files of the target are gone with the next start.
    fn is_thrown_away(&self) -> bool {
        let inside = self.request.target.as_ref();
        self.at == Where::Container && inside.is_some_and(|it| it.setting("mode") == "new")
    }

    fn change(&self) -> Change {
        let locale = self.locale();
        let file = self.settings.get("file");
        let text = self.lines();
        let inside = self.request.target.as_ref();
        let title = inside.map_or_else(
            || t!("debugger.php.setup.change_here", locale = locale),
            |it| {
                t!(
                    "debugger.php.setup.change_in",
                    locale = locale,
                    name = it.name
                )
            },
        );
        let writes = !file.is_empty() && self.settings.is("writable") && !self.is_thrown_away();
        let about = if file.is_empty() {
            t!("debugger.php.setup.lines_ini", locale = locale)
        } else if !writes {
            t!("debugger.php.setup.lines_file", locale = locale)
        } else if self.settings.is("there") {
            t!("debugger.php.setup.file_again", locale = locale)
        } else {
            t!("debugger.php.setup.file_new", locale = locale)
        };
        let args = ["-n", "-r", WRITE, "--", file, &text];
        let write = writes.then(|| Command::new("php").args(args));
        let restart = self.restart().filter(|_| writes);
        Change {
            title: title.into_owned(),
            about: about.into_owned(),
            file: file.to_owned(),
            notices: self.notices(writes, restart.is_some()),
            text,
            write,
            restart,
        }
    }

    fn notices(&self, writes: bool, restarts: bool) -> Vec<Notice> {
        let locale = self.locale();
        let mut notices = Vec::new();
        let mut note = |title: &str, text: &str| {
            notices.push(Notice {
                title: t!(title, locale = locale).into_owned(),
                text: t!(text, locale = locale).into_owned(),
            });
        };
        if self.at == Where::Container {
            note("debugger.php.setup.lost", "debugger.php.setup.lost.about");
        }
        if writes && !restarts {
            note(
                "debugger.php.setup.restart",
                "debugger.php.setup.restart.about",
            );
        }
        notices
    }

    /// The signal with which the server of a container reads its settings again.
    fn restart(&self) -> Option<Command> {
        let first = self.place.get("first");
        let signal = match first {
            _ if self.at != Where::Container => return None,
            _ if first.starts_with("php-fpm") => "USR2",
            "apache2" | "httpd" => "USR1",
            _ => return None,
        };
        Some(Command::new("sh").args(["-c", &format!("kill -{signal} 1")]))
    }

    /// How to install Xdebug where this PHP is.
    fn steps(&self) -> Steps {
        let locale = self.locale();
        let (major, minor) = numbers(self.place.get("php"));
        let text = |key: &str| t!(key, locale = locale).into_owned();
        let mut steps = Vec::new();
        let (install, packaged) = self.install((major, minor));
        let mut note = String::new();
        match self.at {
            Where::Container => {
                let code = if packaged || !self.place.is("image") {
                    format!("RUN {install}")
                } else {
                    format!("RUN {install} \\\n  && docker-php-ext-enable xdebug")
                };
                steps.push(Step {
                    text: text("debugger.php.setup.dockerfile"),
                    code,
                    ..Step::default()
                });
                let command = self.request.target.as_ref().and_then(build);
                steps.push(Step {
                    text: text("debugger.php.setup.build"),
                    command: command.unwrap_or_default(),
                    ..Step::default()
                });
                note = text("debugger.php.setup.no_install");
            }
            Where::Here if self.request.os == Some(Os::Windows) => steps.push(Step {
                text: text("debugger.php.setup.wizard"),
                code: "https://xdebug.org/wizard".into(),
                ..Step::default()
            }),
            // The terminal is on this computer.
            Where::Here => steps.push(Step {
                text: text("debugger.php.setup.install_here"),
                command: install,
                ..Step::default()
            }),
            Where::Wsl | Where::Remote => steps.push(Step {
                text: text("debugger.php.setup.install_there"),
                code: install,
                ..Step::default()
            }),
        }
        steps.push(Step {
            text: text("debugger.php.setup.check_again"),
            ..Step::default()
        });
        let inside = self.request.target.as_ref();
        let inside = inside.map_or_else(String::new, |it| format!(" · {}", it.name));
        Steps {
            title: t!("debugger.setup.install", locale = locale, name = "Xdebug").into_owned(),
            about: format!("PHP {major}.{minor}{inside}"),
            steps,
            note,
        }
    }

    /// The command that installs Xdebug, and whether a package of the system turns it on too.
    fn install(&self, (major, minor): (u32, u32)) -> (String, bool) {
        let systems: Vec<&str> = self.place.get("system").split(' ').collect();
        let is = |name: &str| systems.contains(&name);
        let container = self.at == Where::Container;
        let sudo = if container { "" } else { "sudo " };
        let yes = if container { " -y" } else { "" };
        // The last one for PHP 7.
        let pecl = if major < 8 { "xdebug-3.1.6" } else { "xdebug" };
        if self.place.is("image") {
            let tools = if is("alpine") {
                "apk add --no-cache $PHPIZE_DEPS linux-headers \\\n  && "
            } else {
                ""
            };
            return (format!("{tools}pecl install {pecl}"), false);
        }
        if is("debian") || is("ubuntu") {
            let update = if container { "apt-get update && " } else { "" };
            let package = format!("php{major}.{minor}-xdebug");
            (
                format!("{update}{sudo}apt-get install{yes} {package}"),
                true,
            )
        } else if is("alpine") {
            let package = format!("php{major}{minor}-pecl-xdebug");
            (format!("{sudo}apk add --no-cache {package}"), true)
        } else if is("fedora") || is("rhel") {
            (format!("{sudo}dnf install{yes} php-pecl-xdebug3"), true)
        } else {
            (format!("pecl install {pecl}"), false)
        }
    }
}

/// The command on this computer that builds the image of a service and starts it.
fn build(inside: &Inside) -> Option<String> {
    let service = inside.setting("service");
    let elsewhere = ["through", "context"]
        .iter()
        .any(|it| !inside.setting(it).is_empty());
    if inside.kind != "compose" || service.is_empty() || elsewhere {
        return None;
    }
    let mut words = vec!["docker", "compose"];
    let files = inside.setting("files").split(',').map(str::trim);
    for file in files.filter(|file| !file.is_empty()) {
        words.extend(["-f", file]);
    }
    let project = inside.setting("project");
    if !project.is_empty() {
        words.extend(["-p", project]);
    }
    words.extend(["up", "-d", "--build", service]);
    // Nothing of it may mean more to a shell.
    let plain = |word: &&str| {
        let fits = |letter: char| letter.is_alphanumeric() || "-_./".contains(letter);
        word.chars().all(fits)
    };
    words.iter().all(plain).then(|| words.join(" "))
}

#[cfg(test)]
mod tests;
