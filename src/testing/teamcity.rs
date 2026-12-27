//! The service messages of `TeamCity`, which `PHPUnit` and Codeception write while they run:
//! `##teamcity[testFailed name='testAdd' message='…']`.
//!
//! They come as soon as something happens, so they tell which test ran when the program died.
//! They stand among what tests print, also at the end of a line without a line break. A test can
//! print such messages itself, so only those of the program, by their `flowId`, count.

use super::Status;
use std::time::Duration;

const START: &str = "##teamcity[";
/// More text than any message or line has. The rest is left out.
const LONGEST: usize = 4 * 1024 * 1024;

/// One message.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Message<'t> {
    pub name: &'t str,
    values: Vec<(&'t str, String)>,
}

impl Message<'_> {
    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        let found = self.values.iter().find(|(known, _)| *known == key);
        found.map(|(_, value)| value.as_str())
    }
}

/// Finds the first message in a line: what stands before it, the message, and what follows.
fn find(line: &str) -> Option<(&str, Message<'_>, &str)> {
    line.match_indices(START).find_map(|(at, _)| {
        let (message, rest) = read(&line[at + START.len()..])?;
        Some((&line[..at], message, rest))
    })
}

/// Reads a message after its start.
fn read(text: &str) -> Option<(Message<'_>, &str)> {
    let end = text.find(|c: char| !c.is_ascii_alphanumeric())?;
    let (name, mut rest) = text.split_at(end);
    let mut message = Message {
        name,
        values: Vec::new(),
    };
    loop {
        rest = rest.trim_start_matches(' ');
        if let Some(rest) = rest.strip_prefix(']') {
            return (!name.is_empty()).then_some((message, rest));
        }
        let (key, value) = rest.split_once("='")?;
        if !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return None;
        }
        let (value, after) = unescape(value)?;
        message.values.push((key, value));
        rest = after;
    }
}

/// Reads a value up to its closing quote.
fn unescape(text: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' => return Some((value, &text[at + 1..])),
            '|' => match chars.next()?.1 {
                'n' => value.push('\n'),
                'r' => value.push('\r'),
                '0' => {
                    let code = text.get(at + 3..at + 7)?;
                    value.push(char::from_u32(u32::from_str_radix(code, 16).ok()?)?);
                    chars.nth(4)?;
                }
                other => value.push(other),
            },
            other => value.push(other),
        }
    }
    None
}

/// The test or class that a message is about.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Place {
    /// The file, as the program sees it.
    pub file: String,
    pub class: String,
    /// The method, and after it what tells its data set.
    pub test: String,
}

/// Reads `php_qn:///app/tests/CalcTest.php::\App\Tests\CalcTest::testAdd`.
fn place(hint: &str) -> Option<Place> {
    let (file, name) = hint.strip_prefix("php_qn://")?.split_once("::\\")?;
    let (class, test) = name.split_once("::").unwrap_or((name, ""));
    Some(Place {
        file: file.to_owned(),
        class: class.to_owned(),
        test: test.to_owned(),
    })
}

/// What became of a test.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Outcome {
    pub place: Place,
    pub status: Status,
    /// What went wrong, and where.
    pub text: String,
    pub time: Option<Duration>,
}

/// Follows the messages of one run.
#[derive(Default)]
pub(crate) struct Reader {
    line: String,
    flow: Option<String>,
    suites: Vec<(String, Option<Place>)>,
    /// The test that runs.
    current: Option<Outcome>,
    /// What was printed since the last message.
    printed: String,
    /// How many tests the program wanted to run.
    pub count: usize,
    /// How many suites have ended.
    pub closed: usize,
    pub finished: usize,
}

/// What was read.
#[derive(Debug, PartialEq)]
pub(crate) enum Event {
    /// A test that starts, with the status [`Status::Running`], or that has ended.
    Test(Outcome),
    /// A line that is not a message.
    Printed(String),
}

impl Reader {
    pub(crate) fn read(&mut self, text: &str, events: &mut Vec<Event>) {
        for piece in text.split_inclusive('\n') {
            let room = LONGEST.saturating_sub(self.line.len());
            self.line
                .push_str(&piece[..piece.floor_char_boundary(room)]);
            if piece.ends_with('\n') {
                let line = std::mem::take(&mut self.line);
                self.whole(line.trim_end_matches(['\n', '\r']), events);
            }
        }
    }

    /// Reads what follows the last line break.
    pub(crate) fn end(&mut self, events: &mut Vec<Event>) {
        let line = std::mem::take(&mut self.line);
        if !line.is_empty() {
            self.whole(&line, events);
        }
    }

    /// The test that has not ended, and what was printed since it began.
    pub(crate) fn unfinished(&mut self) -> Option<(Outcome, String)> {
        let printed = std::mem::take(&mut self.printed);
        self.current.take().map(|test| (test, printed))
    }

    /// Whether all tests that were to run have ended, as far as the messages tell.
    pub(crate) fn is_whole(&self) -> bool {
        self.current.is_none() && self.suites.is_empty()
    }

    fn whole(&mut self, line: &str, events: &mut Vec<Event>) {
        let mut rest = line;
        while let Some((before, message, after)) = find(rest) {
            let own = match (&self.flow, message.get("flowId")) {
                (Some(flow), Some(id)) => flow == id,
                (None, _) => true,
                (Some(_), None) => false,
            };
            // One that a test printed is text.
            let text = if own {
                before
            } else {
                &rest[..rest.len() - after.len()]
            };
            self.print(text, events);
            if own {
                self.message(&message, events);
            }
            rest = after;
        }
        self.print(rest, events);
    }

    fn print(&mut self, text: &str, events: &mut Vec<Event>) {
        if text.is_empty() {
            return;
        }
        if self.printed.len() < 64 * 1024 {
            self.printed.push_str(text);
            self.printed.push('\n');
        }
        events.push(Event::Printed(text.to_owned()));
    }

    fn message(&mut self, message: &Message<'_>, events: &mut Vec<Event>) {
        let name = message.get("name").unwrap_or_default();
        match message.name {
            "testCount" => {
                self.count += message
                    .get("count")
                    .and_then(|count| count.parse::<usize>().ok())
                    .unwrap_or_default();
                self.learn_flow(message);
            }
            "testSuiteStarted" => {
                // Codeception's script does not count its tests.
                self.learn_flow(message);
                let place = message.get("locationHint").and_then(place);
                self.suites.push((name.to_owned(), place));
            }
            "testSuiteFinished" => {
                // PHPUnit 11 ends a suite twice when its `setUpBeforeClass` failed.
                if self.suites.last().is_some_and(|(open, _)| open == name) {
                    self.suites.pop();
                    self.closed += 1;
                }
            }
            "testStarted" => {
                self.printed.clear();
                let place = message.get("locationHint").and_then(place);
                self.current = Some(Outcome {
                    place: place.unwrap_or_else(|| self.within(name)),
                    status: Status::Running,
                    text: String::new(),
                    time: None,
                });
                events.extend(self.current.clone().map(Event::Test));
            }
            "testFailed" => {
                let status = told(message).unwrap_or(Status::Failed);
                self.outcome(name, status, &details(message), events);
            }
            "testIgnored" => {
                // PHPUnit 9 has a place for skipped tests too, and does not tell them apart.
                let status = match message.get("details") {
                    Some(place) if !place.starts_with(' ') && !place.is_empty() => {
                        Status::Incomplete
                    }
                    _ => Status::Skipped,
                };
                let status = told(message).unwrap_or(status);
                self.outcome(name, status, &details(message), events);
            }
            // What a test left behind, such as a file with a page it saw.
            "testStdOut" => {
                if let Some(test) = &mut self.current {
                    let said = message.get("out").unwrap_or_default();
                    test.text.push_str("\n\n");
                    test.text.push_str(said);
                }
            }
            "testFinished" => {
                let Some(mut test) = self.current.take() else {
                    return;
                };
                if test.status == Status::Running {
                    test.status = Status::Passed;
                }
                // In milliseconds.
                let time = message.get("duration").and_then(|time| time.parse().ok());
                let time = time.map(|time: f64| Duration::try_from_secs_f64(time / 1000.0));
                test.time = time.and_then(Result::ok);
                self.finished += 1;
                self.printed.clear();
                events.push(Event::Test(test));
            }
            _ => {}
        }
    }

    /// The program itself is the first to tell of a count or a suite: tests run after it.
    fn learn_flow(&mut self, message: &Message<'_>) {
        if self.flow.is_none() {
            self.flow = message.get("flowId").map(str::to_owned);
        }
    }

    /// A test without a place of its own belongs to the innermost suite.
    fn within(&self, name: &str) -> Place {
        let suite = self
            .suites
            .iter()
            .rev()
            .find_map(|(_, place)| place.clone());
        let mut place = suite.unwrap_or_default();
        // A class whose preparation failed is named like a test.
        if place.class != name {
            name.clone_into(&mut place.test);
        }
        place
    }

    fn outcome(&mut self, name: &str, status: Status, text: &str, events: &mut Vec<Event>) {
        if let Some(test) = &mut self.current {
            // A test can fail and then be risky too.
            if !test.status.is_failure() {
                test.status = status;
            }
            if !test.text.is_empty() {
                test.text.push_str("\n\n");
            }
            test.text.push_str(text);
        } else {
            // Never started, such as one that depends on a failed test.
            self.finished += 1;
            events.push(Event::Test(Outcome {
                place: self.within(name),
                status,
                text: text.to_owned(),
                time: None,
            }));
        }
    }
}

/// What became of a test, when the message says so exactly. `PHPUnit` does not.
fn told(message: &Message<'_>) -> Option<Status> {
    Some(match message.get("kind")? {
        "failure" => Status::Failed,
        "error" => Status::Errored,
        "warning" => Status::Warned,
        "risky" => Status::Risky,
        "skipped" => Status::Skipped,
        "incomplete" => Status::Incomplete,
        _ => return None,
    })
}

/// The message with the values that differ and the places.
fn details(message: &Message<'_>) -> String {
    let mut parts = vec![message.get("message").unwrap_or_default().trim().to_owned()];
    if let (Some(expected), Some(actual)) = (message.get("expected"), message.get("actual")) {
        parts.push(format!("--- Expected\n{expected}\n+++ Actual\n{actual}"));
    }
    let places = message.get("details").unwrap_or_default().lines();
    parts.push(
        places
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned(),
    );
    parts.retain(|part| !part.is_empty());
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(text: &str) -> (Reader, Vec<Event>) {
        let mut reader = Reader::default();
        let mut events = Vec::new();
        // Pieces of any size give the same events.
        for piece in text.split_inclusive(['e', '|']) {
            reader.read(piece, &mut events);
        }
        reader.end(&mut events);
        (reader, events)
    }

    #[test]
    fn values_are_unescaped() {
        let line = "said##teamcity[testFailed name='a |'b|' ||' message='x|ny|r |[z|] |0x017C' flowId='1'] rest";
        let (before, message, rest) = find(line).expect("a message");
        assert_eq!((before, rest), ("said", " rest"));
        assert_eq!(message.name, "testFailed");
        assert_eq!(message.get("name"), Some("a 'b' |"));
        assert_eq!(message.get("message"), Some("x\ny\r [z] ż"));
        assert_eq!(message.get("other"), None);
    }

    #[test]
    fn broken_messages_are_text() {
        for line in [
            "##teamcity[",
            "##teamcity[]",
            "##teamcity[x",
            "##teamcity[x name",
            "##teamcity[x name='a",
            "##teamcity[x name='a|",
            "##teamcity[x name='a|0x01",
            "##teamcity[x name='a|0xżźćń']",
            "##teamcity[x na me='a']",
        ] {
            assert_eq!(find(line), None, "{line}");
        }
    }

    #[test]
    fn messages_that_a_test_prints_do_not_count() {
        let (reader, events) = read_all(
            "##teamcity[testCount count='2' flowId='7']\n\
             ##teamcity[testStarted name='testA' locationHint='php_qn:///t/ATest.php::\\N\\ATest::testA' flowId='7']\n\
             ##teamcity[testFinished name='testB' flowId='1']\n##teamcity[testFinished name='testA']\nno end##teamcity[x name='a']##teamcity[testFinished name='testA' duration='0' flowId='7']\n",
        );
        let tests: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Test(test) if test.status != Status::Running => {
                    Some((test.place.class.as_str(), test.place.test.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(tests, [("N\\ATest", "testA")]);
        assert!(events.contains(&Event::Printed("no end##teamcity[x name='a']".into())));
        assert_eq!((reader.count, reader.finished), (2, 1));
    }

    #[test]
    fn the_first_suite_tells_whose_messages_count() {
        // As the script of Codeception, which sends no count, with a test that prints a message.
        let start = "##teamcity[testStarted name='A:x' locationHint='php_qn:///t/ACest.php::\\Unit::A:x' flowId='7']\n";
        let (reader, events) = read_all(&format!(
            "##teamcity[testStdOut name='early' out='x' flowId='7']\n\
             ##teamcity[testSuiteStarted name='run' flowId='7']\n{start}\
             ##teamcity[testFinished name='A:x']\n##teamcity[testFinished name='A:x' flowId='1']\n\
             ##teamcity[testFailed name='A:x' kind='failure' message='no' flowId='7']\n\
             ##teamcity[testFinished name='A:x' flowId='7']\n\
             ##teamcity[testSuiteFinished name='run' flowId='7']\n",
        ));
        let tests: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Test(test) if test.status != Status::Running => {
                    Some((test.place.test.as_str(), test.status))
                }
                _ => None,
            })
            .collect();
        assert_eq!(tests, [("A:x", Status::Failed)]);
        assert!(reader.is_whole());
    }

    #[test]
    fn a_line_without_an_end_is_not_kept_without_a_limit() {
        let mut reader = Reader::default();
        for _ in 0..12 {
            reader.read(&"ż".repeat(512 * 1024), &mut Vec::new());
        }
        assert!(reader.line.len() <= LONGEST);
    }
}
