//! What a breakpoint does besides stopping at its line, and the exceptions that stop a program.

use neruvik_plugin_api::debuggers::{self, Count};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// When a breakpoint counts that the program comes to again and again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hits {
    /// The first hits are passed.
    From(u32),
    Exactly(u32),
    /// Each time after so many.
    Every(u32),
}

impl Hits {
    pub fn count(self) -> u32 {
        match self {
            Self::From(count) | Self::Exactly(count) | Self::Every(count) => count,
        }
    }

    /// As the adapter reads it.
    fn written(self, dialect: &Dialect) -> String {
        let count = self.count();
        match (dialect.of_adapter.count, self) {
            (Count::From, _) => count.to_string(),
            (Count::Passed, _) => count.saturating_sub(1).to_string(),
            (Count::Signed, Self::From(_)) => format!(">={count}"),
            (Count::Signed, Self::Exactly(_)) => format!("=={count}"),
            (Count::Signed, Self::Every(_)) => format!("%{count}"),
        }
    }
}

/// What is not the same for all adapters. The plugin of the language says it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Dialect {
    pub of_adapter: debuggers::Dialect,
    /// See [`debuggers::Debugger::counted`].
    pub counted: Option<String>,
}

/// One condition for both, as the plugin of the language writes it.
fn counted(pattern: &str, condition: &str, hits: Hits, (file, line): (&str, usize)) -> String {
    let test = match hits {
        Hits::From(count) => format!(">= {count}"),
        Hits::Exactly(count) => format!("== {count}"),
        Hits::Every(count) => format!("% {count} == 0"),
    };
    let place = json!(format!("{file}:{line}")).to_string();
    // What the person wrote comes last, so that nothing in it is replaced.
    pattern
        .replace("${test}", &test)
        .replace("${place}", &place)
        .replace("${condition}", condition)
}

/// A breakpoint of a line.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Breakpoint {
    /// It stays in the list, and the program passes it.
    pub off: bool,
    /// An expression of the language. It always stops without one.
    pub condition: String,
    pub hits: Option<Hits>,
    /// A text to print in place of a stop.
    pub log: String,
}

/// How a breakpoint is drawn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Look {
    Plain,
    Conditional,
    Prints,
    Off,
}

impl Breakpoint {
    pub fn look(&self) -> Look {
        if self.off {
            Look::Off
        } else if !self.log.is_empty() {
            Look::Prints
        } else if !self.condition.is_empty() || self.hits.is_some() {
            Look::Conditional
        } else {
            Look::Plain
        }
    }

    /// When it stops and what it prints, in a line. Empty for a plain one.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.condition.is_empty() {
            parts.push(t!("debug_panel.when", condition = self.condition).into_owned());
        }
        parts.extend(self.hits.map(|hits| {
            let n = hits.count();
            let text = match hits {
                Hits::From(_) => t!("debug_panel.hits.from", n = n),
                Hits::Exactly(_) => t!("debug_panel.hits.exactly", n = n),
                Hits::Every(_) => t!("debug_panel.hits.every", n = n),
            };
            text.into_owned()
        }));
        if !self.log.is_empty() {
            parts.push(t!("debug_panel.prints", text = self.log).into_owned());
        }
        parts.join(" \u{b7} ")
    }
}

/// The breakpoints of a file, by their lines from 0.
pub type Lines = BTreeMap<usize, Breakpoint>;

/// The breakpoints that are on, for an adapter.
pub(super) fn request(lines: &Lines, file: &str, dialect: &Dialect) -> Vec<Value> {
    let on = lines.iter().filter(|(_, breakpoint)| !breakpoint.off);
    on.map(|(line, breakpoint)| {
        let mut row = json!({"line": line + 1});
        let condition = &breakpoint.condition;
        match (breakpoint.hits, &dialect.counted) {
            (Some(hits), Some(pattern)) if !condition.is_empty() => {
                row["condition"] = json!(counted(pattern, condition, hits, (file, *line)));
            }
            (hits, _) => {
                if !condition.is_empty() {
                    row["condition"] = json!(condition);
                }
                if let Some(hits) = hits {
                    row["hitCondition"] = json!(hits.written(dialect));
                }
            }
        }
        if !breakpoint.log.is_empty() {
            row["logMessage"] = json!(breakpoint.log);
        }
        row
    })
    .collect()
}

/// The exceptions and errors that stop a program.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Exceptions {
    pub all: bool,
    pub uncaught: bool,
    /// Warnings and others that are no exceptions, see
    /// [`neruvik_plugin_api::debuggers::Exceptions::errors`].
    pub errors: bool,
    /// Classes, and whether they are on.
    pub classes: BTreeMap<String, bool>,
}

impl Default for Exceptions {
    fn default() -> Self {
        Self {
            all: false,
            uncaught: true,
            errors: false,
            classes: BTreeMap::new(),
        }
    }
}

/// What adapters call every exception that is thrown.
const ALL: [&str; 4] = ["all", "raised", "cpp_throw", "throw"];

impl Exceptions {
    /// For an adapter with these capabilities. None when it knows no exceptions.
    pub(super) fn request(&self, capabilities: &Value) -> Option<Value> {
        let filters = capabilities["exceptionBreakpointFilters"].as_array()?;
        // Those that an adapter has on by itself are the worst ones, such as a panic of Go.
        let on = filters.iter().filter(|it| it["default"] == true);
        let on: Vec<&str> = on.filter_map(|it| it["filter"].as_str()).collect();
        let known: Vec<&str> = filters
            .iter()
            .filter_map(|it| it["filter"].as_str())
            .collect();
        let all = known.iter().find(|filter| ALL.contains(filter));
        let wanted = |filter: &&&str| {
            self.all && Some(*filter) == all
                || self.uncaught && (**filter == "uncaught" || on.contains(*filter))
                || self.errors && **filter == "errors"
        };
        let mut body = json!({"filters": known.iter().filter(wanted).collect::<Vec<_>>()});
        let classes = self.classes.iter().filter(|(_, on)| **on);
        let classes: Vec<&str> = classes.map(|(class, _)| class.as_str()).collect();
        let options = capabilities["supportsExceptionFilterOptions"] == true;
        if let Some(all) = all.filter(|_| options && !self.all && !classes.is_empty()) {
            body["filterOptions"] = json!([{"filterId": all, "condition": classes.join(", ")}]);
        }
        Some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_gets_only_what_is_on() {
        let breakpoint = Breakpoint {
            condition: "total > 2".into(),
            hits: Some(Hits::From(3)),
            log: "total {total}".into(),
            ..Breakpoint::default()
        };
        let off = Breakpoint {
            off: true,
            ..breakpoint.clone()
        };
        let lines = Lines::from([(1, Breakpoint::default()), (4, breakpoint), (6, off)]);
        let expected = json!([
            {"line": 2},
            {"line": 5, "condition": "total > 2", "hitCondition": ">=3", "logMessage": "total {total}"},
        ]);
        assert_eq!(
            json!(request(&lines, "a.py", &Dialect::default())),
            expected
        );
        for (count, written) in [(Count::From, "3"), (Count::Passed, "2")] {
            let mut dialect = Dialect::default();
            dialect.of_adapter.count = count;
            let rows = request(&lines, "a.rs", &dialect);
            assert_eq!(rows[1]["hitCondition"], written);
        }
        let either = Dialect {
            counted: Some("(${condition}) and count(${place}) ${test}".into()),
            ..Dialect::default()
        };
        let either = request(&lines, "a.py", &either);
        assert_eq!(either[1].get("hitCondition"), None);
        let condition = r#"(total > 2) and count("a.py:4") >= 3"#;
        assert_eq!(either[1]["condition"], condition);
    }

    #[test]
    fn a_breakpoint_tells_what_it_does() {
        let mut breakpoint = Breakpoint::default();
        assert_eq!(
            (breakpoint.look(), &*breakpoint.summary()),
            (Look::Plain, "")
        );
        breakpoint.condition = "$item > 60".into();
        breakpoint.hits = Some(Hits::Every(2));
        assert_eq!(breakpoint.look(), Look::Conditional);
        assert_eq!(breakpoint.summary(), "when $item > 60 \u{b7} every 2 hits");
        breakpoint.log = "x".into();
        assert_eq!(breakpoint.look(), Look::Prints);
        breakpoint.off = true;
        assert_eq!(breakpoint.look(), Look::Off);
    }

    #[test]
    fn exceptions_follow_what_the_adapter_knows() {
        let python = json!({"supportsExceptionFilterOptions": true, "exceptionBreakpointFilters":
            [{"filter": "raised"}, {"filter": "uncaught"}, {"filter": "userUnhandled"}]});
        let mut exceptions = Exceptions::default();
        assert_eq!(exceptions.request(&json!({})), None);
        let expected = json!({"filters": ["uncaught"]});
        assert_eq!(exceptions.request(&python), Some(expected));
        let classes = [("KeyError", true), ("OSError", false), ("ValueError", true)];
        exceptions.classes = classes.map(|(name, on)| (name.to_owned(), on)).into();
        let options = json!([{"filterId": "raised", "condition": "KeyError, ValueError"}]);
        let expected = json!({"filters": ["uncaught"], "filterOptions": options});
        assert_eq!(exceptions.request(&python), Some(expected));
        exceptions.all = true;
        let expected = json!({"filters": ["raised", "uncaught"]});
        assert_eq!(exceptions.request(&python), Some(expected));
    }

    #[test]
    fn what_an_adapter_stops_at_by_itself_stays_on() {
        let filters = json!({"exceptionBreakpointFilters": [
            {"filter": "unrecovered-panic", "default": true},
            {"filter": "cpp_throw", "default": false},
        ]});
        let asked = |uncaught| {
            let exceptions = Exceptions {
                uncaught,
                ..Exceptions::default()
            };
            exceptions.request(&filters).expect("it has filters")["filters"].clone()
        };
        assert_eq!(asked(true), json!(["unrecovered-panic"]));
        assert_eq!(asked(false), json!([]));
    }
}
