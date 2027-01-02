//! Reads what the script of Neruvik tells: a list as JSON, and a run as service messages of
//! `TeamCity` among what Codeception and the tests print.

use super::title;
use crate::testing::runner::{Ending, Reader, Stream};
use crate::testing::teamcity::{self, Event, Outcome};
use crate::testing::{Found, Status, Title, tail};
use crate::workspace::JobResult;
use serde::Deserialize;
use std::collections::HashMap;

/// More than the list of any project has.
const LONGEST: usize = 128 * 1024 * 1024;
/// How much of what the program writes besides its messages is kept.
const SAID: usize = 16 * 1024;

const LIST: &str = "##neruvik-list\n";
const LIST_END: &str = "\n##neruvik-end";
const MISSING: &str = "##neruvik-missing";

#[derive(Default, Deserialize)]
#[serde(default)]
struct Listed {
    version: String,
    /// Why there is no list at all.
    error: Option<String>,
    tests: Vec<Test>,
    /// Files that could not be loaded.
    problems: Vec<String>,
    /// Files with tests that Codeception does not load.
    unloaded: Vec<String>,
    /// Tests that run only in an environment.
    environments: Vec<String>,
    /// Suites whose names `codecept run` cannot take.
    skipped_suites: Vec<String>,
    /// Other configurations that this one includes.
    includes: Vec<String>,
}

#[derive(Deserialize)]
struct Test {
    suite: String,
    id: String,
    set: Option<String>,
    file: String,
}

fn version(text: &str) -> Option<(u32, u32)> {
    let mut numbers = text.split(['.', '-']);
    let major = numbers.next()?.parse().ok()?;
    Some((major, numbers.next()?.parse().ok()?))
}

/// Why nothing could start, when that is known.
fn missing(program: &str, said: &str, result: &JobResult) -> Option<String> {
    if let JobResult::Failed(error) = result {
        return Some(t!("testing.phpunit.no_php", error = error).into_owned());
    }
    said.contains(MISSING)
        .then(|| t!("testing.codeception.missing", program = program).into_owned())
}

/// The first names, and how many more there are.
fn some(names: &[String]) -> String {
    const SHOWN: usize = 8;
    let mut text = names[..names.len().min(SHOWN)].join("\n");
    if names.len() > SHOWN {
        text.push_str(&format!("\n+{}", names.len() - SHOWN));
    }
    text
}

/// What the person has to know about tests that are not in the list or cannot run alone.
fn notices(listed: &Listed) -> Option<String> {
    let mut notices = Vec::new();
    let mut add = |names: &[String], message: &dyn Fn(String) -> String| {
        if !names.is_empty() {
            notices.push(message(some(names)));
        }
    };
    add(&listed.problems, &|names| {
        t!("testing.codeception.broken", files = names).into_owned()
    });
    add(&listed.unloaded, &|names| {
        t!("testing.codeception.unloaded", files = names).into_owned()
    });
    add(&listed.environments, &|names| {
        t!("testing.codeception.environments", tests = names).into_owned()
    });
    add(&listed.skipped_suites, &|names| {
        t!("testing.codeception.suites", suites = names).into_owned()
    });
    add(&listed.includes, &|names| {
        t!("testing.codeception.includes", directories = names).into_owned()
    });
    let old = version(&listed.version).is_some_and(|(major, _)| major < 5);
    let sets = listed.tests.iter().any(|test| {
        let class = test.id.rsplit_once(':').map_or("", |(class, _)| class);
        test.set.is_some() && !class.ends_with("Cest") && !test.id.contains(".feature:")
    });
    if old && sets {
        notices.push(t!("testing.codeception.old_sets").into_owned());
    }
    (!notices.is_empty()).then(|| notices.join("\n\n"))
}

#[derive(Default)]
pub(super) struct List {
    program: String,
    output: String,
    errors: String,
}

impl List {
    pub(super) fn new(program: String) -> Self {
        Self {
            program,
            ..Self::default()
        }
    }
}

impl Reader for List {
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found> {
        let kept = match stream {
            Stream::Output => &mut self.output,
            Stream::Errors => &mut self.errors,
        };
        if kept.len() < LONGEST {
            kept.push_str(text);
        }
        Vec::new()
    }

    fn end(self: Box<Self>, result: &JobResult) -> Ending {
        // A project can print while its files are loaded, so the list is looked for.
        let output = self.output.replace("\r\n", "\n");
        let start = output.rfind(LIST);
        let json = start.and_then(|start| {
            let rest = &output[start + LIST.len()..];
            rest.split_once(LIST_END).map(|(json, _)| json)
        });
        let listed: Option<Listed> = json.and_then(|json| serde_json::from_str(json).ok());
        let around = &output[..start.unwrap_or(output.len())];
        let said = format!("{around}\n{}", self.errors);
        let said = tail(said.trim(), 3000).to_owned();
        let Some(listed) = listed else {
            return Ending {
                problem: missing(&self.program, &said, result),
                said,
                ..Ending::default()
            };
        };
        let found: Vec<Found> = listed
            .tests
            .iter()
            .map(|test| {
                let id = format!("{}::{}", test.suite, test.id);
                Found {
                    set: test.set.clone(),
                    file: Some(test.file.clone()),
                    title: Some(title(&id)),
                    ..Found::new(id, Status::Unknown)
                }
            })
            .collect();
        let note = notices(&listed);
        let problem = listed
            .error
            .as_ref()
            .map(|error| t!("testing.codeception.no_list", output = error).into_owned());
        Ending {
            version: version(&listed.version),
            whole: listed.error.is_none(),
            found,
            problem,
            note,
            said,
        }
    }
}

/// A test with its data set.
type Key = (String, Option<String>);

pub(super) struct Run {
    program: String,
    /// The messages of the script.
    messages: teamcity::Reader,
    /// Lines of the standard output, which has no messages.
    output: teamcity::Reader,
    said: String,
    told: HashMap<Key, Found>,
}

/// What a message says, as a result of the explorer.
fn found(outcome: Outcome) -> Found {
    let Outcome {
        place,
        status,
        text,
        time,
    } = outcome;
    // The suite stands where a class stands in the messages of `PHPUnit`.
    let (test, set) = match place.test.split_once('\t') {
        Some((test, set)) => (test, Some(set.to_owned())),
        None => (place.test.as_str(), None),
    };
    let id = format!("{}::{test}", place.class);
    let title: Title = title(&id);
    Found {
        set,
        output: text,
        file: Some(place.file).filter(|file| !file.is_empty()),
        title: Some(title),
        time,
        ..Found::new(id, status)
    }
}

impl Run {
    pub(super) fn new(program: String) -> Self {
        Self {
            program,
            messages: teamcity::Reader::default(),
            output: teamcity::Reader::default(),
            said: String::new(),
            told: HashMap::new(),
        }
    }

    fn say(&mut self, line: &str) {
        // The line with which the program of Composer starts.
        if line.starts_with("#!") {
            return;
        }
        self.said.push_str(line);
        self.said.push('\n');
        if self.said.len() > 2 * SAID {
            let kept = tail(&self.said, SAID).to_owned();
            self.said = kept;
        }
    }

    fn take(&mut self, events: Vec<Event>) -> Vec<Found> {
        let mut results = Vec::new();
        for event in events {
            match event {
                Event::Test(outcome) => {
                    let found = found(outcome);
                    if found.status == Status::Running {
                        results.push(found);
                        continue;
                    }
                    let key = (found.id.clone(), found.set.clone());
                    // One that runs again has failed when it failed once.
                    let failed = |known: &Found| known.status.is_failure();
                    if !self.told.get(&key).is_some_and(failed) || found.status.is_failure() {
                        self.told.insert(key, found.clone());
                        results.push(found);
                    }
                }
                Event::Printed(line) => self.say(&line),
            }
        }
        results
    }
}

impl Reader for Run {
    fn read(&mut self, stream: Stream, text: &str) -> Vec<Found> {
        let mut events = Vec::new();
        match stream {
            Stream::Output => self.output.read(text, &mut events),
            Stream::Errors => self.messages.read(text, &mut events),
        }
        // A test can print messages; only those of the script count, on its own stream.
        if stream == Stream::Output {
            for event in events {
                if let Event::Printed(line) = event {
                    self.say(&line);
                }
            }
            return Vec::new();
        }
        self.take(events)
    }

    fn end(mut self: Box<Self>, result: &JobResult) -> Ending {
        let mut events = Vec::new();
        self.output.end(&mut events);
        for event in events {
            if let Event::Printed(line) = event {
                self.say(&line);
            }
        }
        let mut events = Vec::new();
        self.messages.end(&mut events);
        self.take(events);
        let whole = self.messages.closed > 0 && self.messages.is_whole();
        let stopped = result.was_stopped();
        let said = tail(self.said.trim(), SAID).to_owned();
        let last = tail(&said, 3000);
        if let Some((mut test, printed)) = self.messages.unfinished().filter(|_| !stopped) {
            test.status = Status::Errored;
            let printed = format!("{printed}\n{last}");
            test.text = format!(
                "{}\n\n{}",
                t!("testing.phpunit.died_in"),
                tail(printed.trim(), 6000)
            );
            self.take(vec![Event::Test(test)]);
        }
        let ran = self.messages.finished;
        let mut found: Vec<Found> = std::mem::take(&mut self.told).into_values().collect();
        found.sort_by(|a, b| (&a.id, &a.set).cmp(&(&b.id, &b.set)));
        let failed = found.iter().any(|found| found.status.is_failure());
        let problem = if stopped {
            None
        } else if let Some(problem) = missing(&self.program, &said, result) {
            Some(problem)
        } else if !whole && said.contains("\\_generated\\") && said.contains("not found") {
            // The actions of the testers are written by Codeception, into the project.
            let program = self.program.as_str();
            let text = t!(
                "testing.codeception.unbuilt",
                program = program,
                output = last
            );
            Some(text.into_owned())
        } else if !whole {
            let text = t!(
                "testing.codeception.died",
                ran = ran,
                status = result,
                output = last
            );
            Some(text.into_owned())
        } else if !result.success() && !failed {
            let text = t!("testing.codeception.other", status = result, output = last);
            Some(text.into_owned())
        } else {
            None
        };
        Ending {
            found,
            problem,
            note: None,
            version: None,
            said,
            whole,
        }
    }
}
