//! The reports of one run, put together.

use super::{label, missing, split};
use crate::testing::junit::{self, Entry, Kind};
use crate::testing::runner::{Ending, Reader, Stream};
use crate::testing::teamcity::{self, Event, Outcome};
use crate::testing::{Found, Scope, Status, tail};
use crate::workspace::JobResult;
use std::collections::{HashMap, HashSet};

/// More than the report of any project has.
const LONGEST: usize = 128 * 1024 * 1024;
/// How much of what the program writes besides its reports is kept.
const SAID: usize = 16 * 1024;

/// A test with its data set.
type Key = (String, Option<String>);

pub(super) struct Run {
    program: String,
    version: Option<(u32, u32)>,
    output: teamcity::Reader,
    /// The settings of a project can send everything to the standard error.
    errors: teamcity::Reader,
    /// All of the standard error, which has the report at its end.
    report: String,
    said: String,
    told: HashMap<Key, Found>,
    /// Classes that could not be prepared or were skipped, so that none of their tests ran.
    classes: Vec<Found>,
    /// What went wrong outside of all tests.
    problems: Vec<String>,
}

impl Run {
    pub(super) fn new(program: String) -> Self {
        Self {
            program,
            version: None,
            output: teamcity::Reader::default(),
            errors: teamcity::Reader::default(),
            report: String::new(),
            said: String::new(),
            told: HashMap::new(),
            classes: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn say(&mut self, line: &str) {
        // It is in the first line, which a long output pushes out.
        self.version = self.version.or_else(|| super::version(line));
        self.said.push_str(line);
        self.said.push('\n');
        if self.said.len() > 2 * SAID {
            let kept = tail(&self.said, SAID).to_owned();
            self.said = kept;
        }
    }

    /// Takes what became of a test.
    fn tell(&mut self, outcome: Outcome) -> Option<Found> {
        let Outcome {
            place,
            status,
            text,
            time,
        } = outcome;
        // Version 9 puts a test of its own in place of one that cannot run.
        if place.class.is_empty() || place.class.starts_with("PHPUnit\\Framework\\") {
            if status != Status::Running {
                self.problems.push(text);
            }
            return None;
        }
        let (method, set) = split(&place.test);
        let mut found = Found {
            id: place.class.clone(),
            scope: if method.is_empty() {
                Scope::Group
            } else {
                Scope::Test
            },
            set,
            status,
            output: text,
            file: Some(place.file).filter(|file| !file.is_empty()),
            title: None,
            time,
        };
        if method.is_empty() {
            if status == Status::Running {
                return None;
            }
            // It failed or was skipped before its first test.
            if found.status == Status::Failed {
                found.status = Status::Errored;
            }
            found.set = None;
            self.classes.push(found.clone());
            return Some(found);
        }
        found.id = format!("{}::{method}", place.class);
        // That it runs is no result.
        if status != Status::Running {
            self.keep(found.clone());
        }
        Some(found)
    }

    fn keep(&mut self, found: Found) {
        let key = (found.id.clone(), found.set.clone());
        match self.told.get_mut(&key) {
            // One that is repeated has failed when it failed once.
            Some(known) if known.status.is_failure() && !found.status.is_failure() => {}
            Some(known) => *known = found,
            None => {
                self.told.insert(key, found);
            }
        }
    }

    /// Corrects what the messages told with the report from the end, which is exact.
    fn correct(&mut self, entries: Vec<Entry>) {
        let mut reported = HashSet::new();
        for entry in entries {
            if entry.class.is_empty() || entry.class.starts_with("PHPUnit\\Framework\\") {
                continue;
            }
            let (method, set) = split(&entry.name);
            let key = (format!("{}::{method}", entry.class), set);
            let known = self.told.get(&key);
            let status = known.map_or(Status::Unknown, |found| found.status);
            let text = known.map_or_else(String::new, |found| found.output.clone());
            let (status, mut output) = judge(&entry, status, text);
            if status != Status::Passed && !entry.printed.trim().is_empty() {
                output = format!("{output}\n\n{}", entry.printed.trim());
            }
            let found = Found {
                id: key.0.clone(),
                set: key.1.clone(),
                status,
                output,
                file: Some(entry.file).filter(|file| !file.is_empty()),
                // It is more exact than the milliseconds of the messages.
                time: entry.time.filter(|_| status != Status::Skipped),
                ..Found::default()
            };
            // A repeated test has several entries.
            let failed = self
                .told
                .get(&key)
                .is_some_and(|told| told.status.is_failure());
            if !(reported.contains(&key) && failed && !status.is_failure()) {
                self.told.insert(key.clone(), found);
            }
            reported.insert(key);
        }
        // What only a test printed is not a result.
        self.told.retain(|key, _| reported.contains(key));
    }

    /// Without the report from the end, such as when the project writes it into a file of its own,
    /// only the text tells a risky test from a failed one.
    fn judge_alone(&mut self) {
        const RISKS: [&str; 4] = [
            "This test did not perform any assertions",
            "This test printed output",
            "This test executed code that is not listed",
            "Test code or tested code ",
        ];
        for found in self.told.values_mut() {
            let risky = RISKS.iter().any(|risk| found.output.starts_with(risk));
            if found.status == Status::Failed && risky {
                found.status = Status::Risky;
            }
        }
    }

    /// Reads which tests had warnings, and which could not be made, from the report of events.
    fn events(&mut self, text: &str) {
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let Some(rest) = line.strip_prefix("Test Triggered ") else {
                continue;
            };
            let Some((kind, about)) = rest.split_once(" (") else {
                continue;
            };
            let status = match kind {
                "PHP Warning" | "Warning" | "PHPUnit Warning" => Status::Warned,
                "PHPUnit Error" => Status::Errored,
                _ => continue,
            };
            let mut said = Vec::new();
            while said.len() < 20
                && let Some(line) = lines.next_if(|line| !is_event(line))
            {
                said.push(line);
            }
            let Some(key) = about.rsplit_once(')').and_then(|(about, _)| key(about)) else {
                continue;
            };
            let output = said.join("\n");
            match self.told.get_mut(&key) {
                Some(known) if known.status == Status::Passed => {
                    known.status = status;
                    known.output = output;
                }
                Some(known) if known.status == status => {
                    known.output = format!("{}\n{output}", known.output);
                }
                None if status == Status::Errored => {
                    let found = Found {
                        set: key.1.clone(),
                        output,
                        ..Found::new(key.0.clone(), status)
                    };
                    self.told.insert(key, found);
                }
                _ => {}
            }
        }
    }
}

/// The test in `App\CalcTest::testAdd#a b, unknown if …`.
fn key(about: &str) -> Option<Key> {
    let about = about
        .split_once(", unknown if ")
        .map_or(about, |(about, _)| about);
    let (class, test) = about.split_once("::")?;
    let (method, set) = match test.split_once('#') {
        Some((method, key)) => (method, Some(label(key))),
        None => (test, None),
    };
    Some((format!("{class}::{method}"), set))
}

/// Whether a line of the report of events starts another event.
fn is_event(line: &str) -> bool {
    [
        "Test ",
        "Data Provider ",
        "Event ",
        "Assertion ",
        "Before ",
        "After ",
        "Mock ",
        "PHPUnit ",
        "Bootstrap ",
        "<?xml",
    ]
    .iter()
    .any(|start| line.starts_with(start))
}

/// What the report says about a test, with what the messages told about it.
fn judge(entry: &Entry, told: Status, text: String) -> (Status, String) {
    let Some((kind, what, said)) = &entry.problem else {
        return match told {
            // Since version 10 a risky test is a failed one only in the messages.
            Status::Failed => (Status::Risky, text),
            Status::Risky => (told, text),
            _ => (Status::Passed, String::new()),
        };
    };
    if *kind == Kind::Skipped {
        let status = if told == Status::Incomplete {
            told
        } else {
            Status::Skipped
        };
        return (status, text);
    }
    // The first line has the name of the test, which a line break in a data set makes longer.
    let start = format!("{}::{}", entry.class, entry.name);
    let said = match said.strip_prefix(&start) {
        Some(rest) => rest.split_once('\n').map_or("", |(_, rest)| rest),
        None => said,
    };
    let status = match kind {
        _ if what.ends_with("RiskyTestError") => Status::Risky,
        Kind::Warning => Status::Warned,
        Kind::Error => Status::Errored,
        Kind::Failure | Kind::Skipped => Status::Failed,
    };
    let said = said.trim();
    (
        status,
        if said.is_empty() {
            text
        } else {
            said.to_owned()
        },
    )
}

impl Reader for Run {
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found> {
        let mut events = Vec::new();
        match stream {
            Stream::Output => self.output.read(text, &mut events),
            Stream::Errors => {
                if self.report.len() < LONGEST {
                    self.report.push_str(text);
                }
                self.errors.read(text, &mut events);
            }
        }
        let mut found = Vec::new();
        for event in events {
            match event {
                Event::Test(outcome) => found.extend(self.tell(outcome)),
                Event::Printed(line) if stream == Stream::Output => self.say(&line),
                Event::Printed(_) => {}
            }
        }
        found
    }

    fn count(&self) -> Option<usize> {
        Some(self.output.count + self.errors.count).filter(|count| *count > 0)
    }

    fn end(mut self: Box<Self>, result: &JobResult) -> Ending {
        let mut events = Vec::new();
        self.output.end(&mut events);
        self.errors.end(&mut events);
        for event in events {
            match event {
                Event::Test(outcome) => drop(self.tell(outcome)),
                Event::Printed(line) => self.say(&line),
            }
        }
        let report = std::mem::take(&mut self.report);
        let document = junit::document(&report, "testsuites");
        let whole = document.map(|document| junit::read(&document));
        let unfinished = self
            .output
            .unfinished()
            .or_else(|| self.errors.unfinished());
        let count = self.output.count + self.errors.count;
        let ended = self.output.is_whole() && self.errors.is_whole() && unfinished.is_none();
        match whole.filter(|report| ended && report.whole) {
            Some(whole) => self.correct(whole.entries),
            None => self.judge_alone(),
        }
        self.events(&report);
        let errors = beside(&report);
        if !errors.is_empty() {
            self.say(&errors);
        }
        let stopped = result.was_stopped();
        let died = !ended && !stopped;
        if let Some((mut test, printed)) = unfinished.filter(|_| !stopped) {
            test.status = Status::Errored;
            let printed = format!("{printed}\n{errors}");
            test.text = format!(
                "{}\n\n{}",
                t!("testing.phpunit.died_in"),
                tail(printed.trim(), 6000)
            );
            self.tell(test);
        }
        let mut found: Vec<Found> = std::mem::take(&mut self.told).into_values().collect();
        found.sort_by(|a, b| (&a.id, &a.set).cmp(&(&b.id, &b.set)));
        let ran = self.output.finished + self.errors.finished;
        // Tests of a class that could not be prepared are not counted one by one.
        let whole = ended && count > 0 && (ran >= count || !self.classes.is_empty());
        found.append(&mut self.classes);
        let said = tail(self.said.trim(), SAID).to_owned();
        let last = tail(&said, 3000);
        let failed = found.iter().any(|found| found.status.is_failure());
        let problem = if stopped {
            None
        } else if let Some(problem) = missing(&self.program, &said, result) {
            Some(problem)
        } else if died {
            let text = t!(
                "testing.phpunit.died",
                ran = ran,
                count = count,
                status = result,
                output = last
            );
            Some(text.into_owned())
        } else if !self.problems.is_empty() {
            Some(self.problems.join("\n\n"))
        } else if count > 0 && !whole {
            Some(t!("testing.phpunit.short", ran = ran, count = count).into_owned())
        } else if !result.success() && !failed && count > 0 {
            // For example a project that lets warnings fail the run.
            Some(t!("testing.phpunit.other", status = result, output = last).into_owned())
        } else {
            None
        };
        Ending {
            note: None,
            found,
            problem,
            version: self.version,
            said,
            whole,
        }
    }
}

/// What the standard error has besides the reports: messages of the client of a target, and
/// errors that PHP writes there.
fn beside(report: &str) -> String {
    let mut reports = false;
    let mut kept = Vec::new();
    for line in report.lines() {
        if line.starts_with("PHPUnit Started (") || line.starts_with("<?xml ") {
            reports = true;
        } else if line.starts_with("PHPUnit Finished (") || line == "</testsuites>" {
            reports = false;
        } else if (!reports || line.starts_with("PHP ")) && !line.contains("##teamcity[") {
            kept.push(line);
        }
    }
    tail(kept.join("\n").trim(), SAID).to_owned()
}
