//! Breakpoints and exceptions as an adapter gets them.

use neruvik_debugger::{Exceptions, Hits, Lines};
use neruvik_plugin_api::debuggers::{self, Count};
use serde_json::{Value, json};

/// The number of hits as the adapter reads it.
fn written(hits: Hits, dialect: &Dialect) -> String {
    let count = hits.count();
    match (dialect.of_adapter.count, hits) {
        (Count::From, _) => count.to_string(),
        (Count::Passed, _) => count.saturating_sub(1).to_string(),
        (Count::Signed, Hits::From(_)) => format!(">={count}"),
        (Count::Signed, Hits::Exactly(_)) => format!("=={count}"),
        (Count::Signed, Hits::Every(_)) => format!("%{count}"),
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
                    row["hitCondition"] = json!(written(hits, dialect));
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

/// What adapters call every exception that is thrown.
const ALL: [&str; 4] = ["all", "raised", "cpp_throw", "throw"];

/// The exceptions for an adapter with these capabilities. None when it knows none.
pub(super) fn exceptions(wanted: &Exceptions, capabilities: &Value) -> Option<Value> {
    let filters = capabilities["exceptionBreakpointFilters"].as_array()?;
    // Those that an adapter has on by itself are the worst ones, such as a panic of Go.
    let on = filters.iter().filter(|it| it["default"] == true);
    let on: Vec<&str> = on.filter_map(|it| it["filter"].as_str()).collect();
    let known: Vec<&str> = filters
        .iter()
        .filter_map(|it| it["filter"].as_str())
        .collect();
    let all = known.iter().find(|filter| ALL.contains(filter));
    let is_on = |filter: &&&str| {
        wanted.all && Some(*filter) == all
            || wanted.uncaught && (**filter == "uncaught" || on.contains(*filter))
            || wanted.errors && **filter == "errors"
    };
    let mut body = json!({"filters": known.iter().filter(is_on).collect::<Vec<_>>()});
    let classes = wanted.classes.iter().filter(|(_, on)| **on);
    let classes: Vec<&str> = classes.map(|(class, _)| class.as_str()).collect();
    let options = capabilities["supportsExceptionFilterOptions"] == true;
    if let Some(all) = all.filter(|_| options && !wanted.all && !classes.is_empty()) {
        body["filterOptions"] = json!([{"filterId": all, "condition": classes.join(", ")}]);
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_debugger::Breakpoint;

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
    fn exceptions_follow_what_the_adapter_knows() {
        let python = json!({"supportsExceptionFilterOptions": true, "exceptionBreakpointFilters":
            [{"filter": "raised"}, {"filter": "uncaught"}, {"filter": "userUnhandled"}]});
        let mut exceptions = Exceptions::default();
        assert_eq!(super::exceptions(&exceptions, &json!({})), None);
        let expected = json!({"filters": ["uncaught"]});
        assert_eq!(super::exceptions(&exceptions, &python), Some(expected));
        let classes = [("KeyError", true), ("OSError", false), ("ValueError", true)];
        exceptions.classes = classes.map(|(name, on)| (name.to_owned(), on)).into();
        let options = json!([{"filterId": "raised", "condition": "KeyError, ValueError"}]);
        let expected = json!({"filters": ["uncaught"], "filterOptions": options});
        assert_eq!(super::exceptions(&exceptions, &python), Some(expected));
        exceptions.all = true;
        let expected = json!({"filters": ["raised", "uncaught"]});
        assert_eq!(super::exceptions(&exceptions, &python), Some(expected));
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
            super::exceptions(&exceptions, &filters).expect("it has filters")["filters"].clone()
        };
        assert_eq!(asked(true), json!(["unrecovered-panic"]));
        assert_eq!(asked(false), json!([]));
    }
}
