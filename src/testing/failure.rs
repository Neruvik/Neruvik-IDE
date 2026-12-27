//! Splits what a runner told about a test into the parts that a person looks for: the message,
//! the values that differ, the places in the code and what the test printed.

use super::{Runner, Status};

/// What a part is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Message,
    Expected,
    Actual,
    /// The two values of `assert_eq!`, which does not say which one was expected.
    Left,
    Right,
    /// The calls that led to the failure.
    Trace,
    /// The code of the test.
    Code,
    Output,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub kind: Kind,
    pub lines: Vec<String>,
}

/// The order in which the parts are shown.
const ORDER: [Kind; 8] = [
    Kind::Message,
    Kind::Expected,
    Kind::Actual,
    Kind::Left,
    Kind::Right,
    Kind::Trace,
    Kind::Code,
    Kind::Output,
];

#[derive(Default)]
struct Parts(Vec<Part>);

impl Parts {
    fn add(&mut self, kind: Kind, line: &str) {
        match self.0.iter_mut().find(|part| part.kind == kind) {
            Some(part) => part.lines.push(line.to_owned()),
            None => self.0.push(Part {
                kind,
                lines: vec![line.to_owned()],
            }),
        }
    }

    fn has(&self, kind: Kind) -> bool {
        self.0.iter().any(|part| part.kind == kind)
    }

    /// The parts in their order, without empty lines around them.
    fn end(mut self) -> Vec<Part> {
        for part in &mut self.0 {
            let text = |line: &String| !line.trim().is_empty();
            let end = part.lines.iter().rposition(text).map_or(0, |at| at + 1);
            part.lines.truncate(end);
            let start = part.lines.iter().position(text).unwrap_or(0);
            part.lines.drain(..start);
        }
        self.0.retain(|part| !part.lines.is_empty());
        self.0
            .sort_by_key(|part| ORDER.iter().position(|kind| *kind == part.kind));
        self.0
    }
}

/// The parts of what was told about a test that ended like this.
pub(crate) fn explain(runner: Runner, status: Status, text: &str) -> Vec<Part> {
    let mut parts = Parts::default();
    if !status.is_failure() {
        let kind = match status {
            Status::Passed | Status::Running | Status::Unknown => Kind::Output,
            _ => Kind::Message,
        };
        text.lines().for_each(|line| parts.add(kind, line));
        return parts.end();
    }
    match runner {
        Runner::Cargo => rust(text, &mut parts),
        Runner::Go => go(text, &mut parts),
        Runner::Pytest => python(text, &mut parts),
        Runner::Phpunit | Runner::Codeception => php(text, &mut parts),
    }
    // Nothing of what was told may be missing only because its form is not known.
    if parts.0.is_empty() {
        text.lines().for_each(|line| parts.add(Kind::Message, line));
    }
    parts.end()
}

/// Whether a line is only a path with the number of a line: `/app/tests/CalcTest.php:13`.
fn is_place(line: &str) -> bool {
    let Some((path, number)) = line.trim().rsplit_once(':') else {
        return false;
    };
    let digits = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    let absolute = path.starts_with('/') || path.get(1..3) == Some(":\\");
    digits && (absolute || path.contains(['/', '\\', '.']) && !path.contains(' '))
}

/// The places in the code that a project does not have itself.
fn is_installed(line: &str) -> Option<bool> {
    const PLACES: [&str; 11] = [
        "/vendor/",
        "/node_modules/",
        "/site-packages/",
        "/dist-packages/",
        "/lib/python",
        "/.cargo/registry/",
        "/.cargo/git/",
        "/rustc/",
        "/go/pkg/mod/",
        "/src/testing/testing.go",
        "/src/runtime/",
    ];
    let line = line.trim().replace('\\', "/");
    let line = line.strip_prefix("at ").unwrap_or(&line);
    let has_place = line
        .split([' ', '\t'])
        .any(|word| word.contains('/') && word.contains(':'));
    let path = format!("/{}", line.trim_start_matches("./"));
    has_place.then(|| PLACES.iter().any(|place| path.contains(place)))
}

/// Which lines of a trace are in installed packages. The name of a function stands before its
/// place and goes with it.
pub(crate) fn installed(trace: &[String]) -> Vec<bool> {
    let mut last = true;
    let mut found: Vec<bool> = trace
        .iter()
        .rev()
        .map(|line| {
            last = is_installed(line).unwrap_or(last);
            last
        })
        .collect();
    found.reverse();
    found
}

fn php(text: &str, parts: &mut Parts) {
    let mut lines = text.lines().peekable();
    // What comes after the places was printed by the test.
    let mut placed = false;
    while let Some(line) = lines.next() {
        if line == "--- Expected" {
            if lines.next_if_eq(&"+++ Actual").is_some() {
                // The difference as `diff` writes it.
                while let Some(line) = lines.next_if(|line| line.starts_with(['-', '+', ' ', '@']))
                {
                    match (line.as_bytes()[0], &line[1..]) {
                        (b'-', value) => parts.add(Kind::Expected, value),
                        (b'+', value) => parts.add(Kind::Actual, value),
                        (b' ', value) => {
                            parts.add(Kind::Expected, value);
                            parts.add(Kind::Actual, value);
                        }
                        _ => {}
                    }
                }
            } else {
                // The two whole values.
                for line in lines.by_ref().take_while(|line| *line != "+++ Actual") {
                    parts.add(Kind::Expected, line);
                }
                while let Some(line) = lines.next_if(|line| !line.is_empty()) {
                    parts.add(Kind::Actual, line);
                }
            }
        } else if is_place(line) {
            placed = true;
            parts.add(Kind::Trace, line.trim());
        } else if placed {
            parts.add(Kind::Output, line);
        } else {
            parts.add(Kind::Message, line);
        }
    }
    if !parts.has(Kind::Expected)
        && let Some((actual, expected)) = text.lines().find_map(asserted)
    {
        parts.add(Kind::Expected, expected);
        parts.add(Kind::Actual, actual);
    }
}

/// Reads `Failed asserting that 4 is identical to 5.`: the actual and the expected value.
fn asserted(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim().strip_prefix("Failed asserting that ")?;
    let rest = rest.strip_suffix('.')?;
    // Two strings, arrays or objects are told only as such, and their difference comes below.
    let (actual, expected) = rest
        .split_once(" is identical to ")
        .or_else(|| rest.split_once(" matches expected "))?;
    Some((actual, expected))
}

fn rust(text: &str, parts: &mut Parts) {
    let mut kind = Kind::Output;
    let panics = text.lines().any(|line| is_panic(line).is_some());
    if !panics {
        // An error that the test returned.
        kind = if text.lines().any(|line| line.starts_with("Error: ")) {
            Kind::Output
        } else {
            Kind::Message
        };
    }
    for line in text.lines() {
        if let Some((message, place)) = is_panic(line) {
            if !message.is_empty() {
                parts.add(Kind::Message, message);
            }
            parts.add(Kind::Trace, place);
            kind = Kind::Message;
            continue;
        }
        if line.starts_with("note: run with `RUST_BACKTRACE=") || line.starts_with("note: Some det")
        {
            kind = Kind::Output;
            continue;
        }
        if line == "stack backtrace:" {
            kind = Kind::Trace;
            continue;
        }
        if !panics && line.starts_with("Error: ") {
            kind = Kind::Message;
        }
        let value = match kind {
            Kind::Message | Kind::Left => line
                .strip_prefix("  left: ")
                .map(|value| (Kind::Left, value))
                .or_else(|| Some((Kind::Right, line.strip_prefix(" right: ")?))),
            _ => None,
        };
        match value {
            Some((side, value)) => {
                kind = side;
                parts.add(side, value);
            }
            None => parts.add(kind, line),
        }
    }
}

/// Reads `thread 'a' (12) panicked at src/lib.rs:3:5:`, where the message follows, and the form of
/// older compilers, `thread 'a' panicked at 'message', src/lib.rs:3:5`.
fn is_panic(line: &str) -> Option<(&str, &str)> {
    let (_, rest) = line.strip_prefix("thread '")?.split_once(" panicked at ")?;
    if let Some(place) = rest.strip_suffix(':') {
        return Some(("", place));
    }
    let (message, place) = rest.rsplit_once(", ")?;
    Some((message.trim_matches('\''), place))
}

fn python(text: &str, parts: &mut Parts) {
    let mut printed = false;
    let known = text
        .lines()
        .any(|line| line.starts_with("E  ") || line.starts_with("---"));
    for line in text.lines() {
        if line.starts_with("---") && line.contains(" Captured ") {
            printed = true;
            // Which stream it was.
            parts.add(Kind::Output, line.trim_matches(['-', ' ']));
        } else if printed {
            parts.add(Kind::Output, line);
        } else if !known {
            parts.add(Kind::Message, line);
        } else if line == "E" || line.starts_with("E  ") {
            let message = line[1..].strip_prefix("   ").unwrap_or(line[1..].trim());
            parts.add(Kind::Message, message);
        } else if is_python_place(line) {
            parts.add(Kind::Trace, line);
        } else if !line.starts_with("_ _ _") {
            parts.add(Kind::Code, line);
        }
    }
}

/// `tests/test_calc.py:6: AssertionError`
fn is_python_place(line: &str) -> bool {
    let Some((path, rest)) = line.split_once(".py:") else {
        return false;
    };
    let number = rest.split(':').next().unwrap_or_default();
    !path.starts_with([' ', '>'])
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
}

fn go(text: &str, parts: &mut Parts) {
    let mut kind = Kind::Output;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let told = trimmed.split_once(".go:").is_some_and(|(path, rest)| {
            let number = rest.split(':').next().unwrap_or_default();
            !path.contains(' ')
                && rest.contains(": ")
                && !number.is_empty()
                && number.bytes().all(|byte| byte.is_ascii_digit())
        });
        if line.starts_with("goroutine ") {
            kind = Kind::Trace;
        } else if line.starts_with("panic: ") || kind != Kind::Trace && told {
            kind = Kind::Message;
        } else if kind == Kind::Message && !line.starts_with("        ") && !line.is_empty() {
            // Only deeper lines belong to a message.
            kind = Kind::Output;
        }
        // As testify writes them.
        if let Some(value) = trimmed.strip_prefix("expected: ") {
            parts.add(Kind::Expected, value);
        } else if let Some(value) = trimmed.strip_prefix("actual  : ") {
            parts.add(Kind::Actual, value);
        } else {
            parts.add(kind, if told { trimmed } else { line });
        }
    }
}

#[cfg(test)]
mod tests;
