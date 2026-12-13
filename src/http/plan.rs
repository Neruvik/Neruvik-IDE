//! Running more than one request: the `run` and `import` lines of a `.http` file and the
//! `# @foreach` directive, which sends one request once for each element of a list.
//!
//! ```text
//! import ./auth.http
//! run ./smoke.http
//! run #login (@host=example.org)
//!
//! # @foreach id in {{ids}}
//! GET {{host}}/items/{{id}}?position={{$index}}
//! ```
//!
//! Nothing here touches the editor or the network, so the module can move into a plugin.

use super::syntax::{Block, blocks, request_line, split};
use std::collections::BTreeMap;

/// What a `run` line runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// `run ./other.http`: every request of another file.
    File(String),
    /// `run #name`: the request of that name, in this file or an imported one.
    Named(String),
}

/// A `run` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// The line, counted from zero.
    pub line: usize,
    pub target: Target,
    /// `(@name=value, …)`: variables that apply to what is run.
    pub overrides: BTreeMap<String, String>,
}

/// A step of a file, in the order of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A request, by the line of its request line.
    Request {
        line: usize,
        name: String,
    },
    Run(Run),
}

impl Item {
    pub fn line(&self) -> usize {
        match self {
            Self::Request { line, .. } => *line,
            Self::Run(run) => run.line,
        }
    }
}

/// The path or name after `run` or `import`, and the overrides in parentheses behind it.
fn arguments(text: &str) -> (String, BTreeMap<String, String>) {
    let text = text.trim();
    let (target, rest) = match text.find(" (") {
        Some(at) if text.ends_with(')') => (&text[..at], &text[at + 2..text.len() - 1]),
        _ => (text, ""),
    };
    let overrides = rest
        .split(',')
        .filter_map(|pair| {
            let (name, value) = pair.trim().strip_prefix('@')?.split_once('=')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_owned(), value.trim().to_owned()))
        })
        .collect();
    (target.trim().to_owned(), overrides)
}

/// Whether the line is `run …` or `import …`: it belongs to no request.
pub(super) fn is_statement(line: &str) -> bool {
    let line = line.trim_start();
    ["run ", "import "].iter().any(|word| {
        line.strip_prefix(word)
            .is_some_and(|rest| !rest.trim().is_empty())
    }) && request_line(line).is_none()
}

fn statement(line: usize, text: &str) -> Option<Statement> {
    let text = text.trim();
    if !is_statement(text) {
        return None;
    }
    if let Some(rest) = text.strip_prefix("import ") {
        return Some(Statement::Import(arguments(rest).0));
    }
    let (target, overrides) = arguments(text.strip_prefix("run ")?);
    let target = match target.strip_prefix('#') {
        Some(name) => Target::Named(name.trim().to_owned()),
        None => Target::File(target),
    };
    Some(Statement::Run(Run {
        line,
        target,
        overrides,
    }))
}

enum Statement {
    Import(String),
    Run(Run),
}

/// The statements that stand before the request of a block, or all of a block without one.
fn statements(block: &Block<'_>) -> Vec<Statement> {
    let mut found = Vec::new();
    for &(number, line) in &block.lines {
        if let Some(statement) = statement(number, line) {
            found.push(statement);
        } else if request_line(line).is_some_and(|_| !super::syntax::is_comment(line)) {
            break;
        }
    }
    found
}

/// The files `import` lines name, in order.
pub fn imports(text: &str) -> Vec<String> {
    blocks(text)
        .iter()
        .flat_map(|block| statements(block))
        .filter_map(|statement| match statement {
            Statement::Import(path) => Some(path),
            Statement::Run(_) => None,
        })
        .collect()
}

/// The requests and `run` lines of a file, in order.
pub fn items(text: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for block in blocks(text) {
        for statement in statements(&block) {
            if let Statement::Run(run) = statement {
                items.push(Item::Run(run));
            }
        }
        if let Some(parts) = split(&block) {
            let name = if block.name.is_empty() {
                parts.target.clone()
            } else {
                block.name.clone()
            };
            items.push(Item::Request {
                line: parts.line,
                name,
            });
        }
    }
    items.sort_by_key(Item::line);
    items
}

/// The line of the request named `name`.
pub fn named(text: &str, name: &str) -> Option<usize> {
    blocks(text)
        .iter()
        .filter(|block| block.name == name)
        .find_map(|block| split(block).map(|parts| parts.line))
}

/// The lines of the `run` statements of a file, for the gutter.
pub fn run_lines(text: &str) -> Vec<usize> {
    blocks(text)
        .iter()
        .flat_map(|block| statements(block))
        .filter_map(|statement| match statement {
            Statement::Run(run) => Some(run.line),
            Statement::Import(_) => None,
        })
        .collect()
}

/// `name in list`: the variable that takes each element, and where the list comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foreach {
    pub variable: String,
    /// `{{ids}}`, a variable name, or a list written out.
    pub source: String,
}

/// The `# @foreach` directive of the request whose request line is `line`.
pub fn foreach(text: &str, line: usize) -> Option<Foreach> {
    let block = blocks(text)
        .into_iter()
        .find(|block| split(block).is_some_and(|parts| parts.line == line))?;
    let rest = split(&block)?.foreach?;
    let (variable, source) = rest.split_once(" in ")?;
    let variable = variable.trim();
    (!variable.is_empty() && !variable.contains(char::is_whitespace)).then(|| Foreach {
        variable: variable.to_owned(),
        source: source.trim().to_owned(),
    })
}

/// A list: a JSON array, or values separated by commas.
pub fn elements(text: &str) -> Vec<String> {
    if let Ok(serde_json::Value::Array(values)) = serde_json::from_str(text) {
        return values
            .into_iter()
            .map(|value| match value {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            })
            .collect();
    }
    text.split(',')
        .map(str::trim)
        .filter(|element| !element.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The name of the variable that holds the position of the element in the list.
pub const INDEX: &str = "$index";

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "import ./auth.http
@host = http://a.test

### Smoke
run ./smoke.http

### Log in again
run #login (@host=example.org, @user = ada)

### Items
# @foreach id in {{ids}}
GET {{host}}/items/{{id}}
";

    #[test]
    fn run_and_import_lines_are_read_with_their_overrides() {
        assert_eq!(imports(FILE), ["./auth.http"]);
        let found = items(FILE);
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0],
            Item::Run(Run {
                line: 4,
                target: Target::File("./smoke.http".into()),
                overrides: BTreeMap::new(),
            })
        );
        let Item::Run(second) = &found[1] else {
            panic!("a run line: {:?}", found[1]);
        };
        assert_eq!(second.target, Target::Named("login".into()));
        assert_eq!(second.overrides["host"], "example.org");
        assert_eq!(second.overrides["user"], "ada");
        assert_eq!(
            found[2],
            Item::Request {
                line: 11,
                name: "Items".into()
            }
        );
        assert_eq!(run_lines(FILE), [4, 7]);
    }

    #[test]
    fn a_statement_does_not_hide_the_request_below_it() {
        let text = "run #login\nGET http://a.test/x\n";
        assert_eq!(super::super::request_lines(text), [1]);
        assert_eq!(items(text).len(), 2);
        // The word `run` in a body is text.
        let body = "POST http://a.test\n\nrun #login\n";
        assert_eq!(items(body).len(), 1);
    }

    #[test]
    fn named_requests_are_found_by_their_name() {
        let text =
            "### login\nPOST http://a.test/login\n\n###\n# @name = other\nGET http://a.test/o\n";
        assert_eq!(named(text, "login"), Some(1));
        assert_eq!(named(text, "other"), Some(5));
        assert_eq!(named(text, "nope"), None);
    }

    #[test]
    fn foreach_names_the_variable_and_the_list() {
        assert_eq!(
            foreach(FILE, 11),
            Some(Foreach {
                variable: "id".into(),
                source: "{{ids}}".into()
            })
        );
        assert_eq!(foreach("GET http://a.test\n", 0), None);
        assert_eq!(elements("[1, \"b\", true]"), ["1", "b", "true"]);
        assert_eq!(elements("a, b ,,c"), ["a", "b", "c"]);
    }
}
