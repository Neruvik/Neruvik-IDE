//! The list of `--list-tests-xml`: `testCaseClass` and `testCaseMethod` up to version 10, with the
//! data set in an attribute, and `testClass` and `testMethod` with the file since version 11.

use super::{label, missing, version};
use crate::testing::junit::{attribute, document};
use crate::testing::runner::{Ending, Reader, Stream};
use crate::testing::{Found, Status, tail};
use crate::workspace::JobResult;
use quick_xml::events::Event;

/// More than the list of any project has.
const LONGEST: usize = 128 * 1024 * 1024;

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
        let document =
            document(&self.output, "testSuite").or_else(|| document(&self.output, "tests"));
        let Tests { found, broken } = document.as_deref().map_or_default(tests);
        let around = document.map_or_else(
            || self.output.clone(),
            |_| {
                let start = self.output.find("<?xml ").unwrap_or(self.output.len());
                let end = self.output.rfind("</test").unwrap_or(self.output.len());
                let after = self.output[end..]
                    .split_once('\n')
                    .map_or("", |(_, rest)| rest);
                format!("{}{after}", &self.output[..start])
            },
        );
        let said = format!("{around}\n{}", self.errors);
        let said = tail(said.trim(), 3000).to_owned();
        // A list can come with errors: tests whose data provider failed are not in it.
        let problem = (!found.is_empty() && (broken || !result.success()))
            .then(|| t!("testing.phpunit.incomplete_list", output = said).into_owned());
        let problem = problem.or_else(|| missing(&self.program, &said, result));
        Ending {
            note: None,
            version: version(&self.output),
            found,
            problem,
            said,
            whole: result.success(),
        }
    }
}

#[derive(Default)]
struct Tests {
    found: Vec<Found>,
    /// Version 9 lists a test of its own in place of one that cannot run.
    broken: bool,
}

fn tests(document: &str) -> Tests {
    let mut reader = quick_xml::reader::Reader::from_str(document);
    let mut tests = Tests::default();
    let (mut class, mut file) = (String::new(), None);
    while let Ok(event) = reader.read_event() {
        let tag = match event {
            Event::Eof => break,
            Event::Start(tag) | Event::Empty(tag) => tag,
            _ => continue,
        };
        match tag.name().as_ref() {
            "testCaseClass" | "testClass" => {
                class = attribute(&tag, "name");
                file = Some(attribute(&tag, "file")).filter(|file| !file.is_empty());
            }
            "testCaseMethod" | "testMethod" if class.starts_with("PHPUnit\\Framework\\") => {
                tests.broken = true;
            }
            "testCaseMethod" | "testMethod" => {
                let id = format!("{class}::{}", attribute(&tag, "name"));
                let set = attribute(&tag, "dataSet");
                let set = if set.is_empty() {
                    let whole = attribute(&tag, "id");
                    let key = whole
                        .strip_prefix(&id)
                        .and_then(|rest| rest.strip_prefix('#'));
                    key.map(label)
                } else {
                    Some(set)
                };
                tests.found.push(Found {
                    set,
                    file: file.clone(),
                    ..Found::new(id, Status::Unknown)
                });
            }
            _ => {}
        }
    }
    tests
}
