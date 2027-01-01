//! The values of the function that the program stopped in, for the ends of its lines.

use crate::debugger::{State, Variable};
use crate::folding::blocks;
use crate::{App, Document};
use std::ops::Range;

/// A longer value is cut.
const LONGEST: usize = 40;

impl App {
    /// The line, from 0, where the program stopped in this document.
    pub(crate) fn stopped_line(&self, tab: &Document) -> Option<usize> {
        let root = self.workspace.as_ref()?.root();
        self.debugger.stopped_at(root, &tab.relative)
    }

    /// The values to show after lines. Changed text has other lines than the program.
    pub(crate) fn debug_notes(&self, tab: &Document) -> Vec<(usize, String)> {
        let Some(line) = self.stopped_line(tab).filter(|_| !tab.dirty()) else {
            return Vec::new();
        };
        let Some(session) = &self.debugger.session else {
            return Vec::new();
        };
        if !matches!(session.state, State::Stopped { .. }) {
            return Vec::new();
        }
        let Some(frame) = session.frames.get(session.frame) else {
            return Vec::new();
        };
        // What is watched is not in the code.
        let scopes = session.variables.iter();
        let locals = scopes.skip_while(|row| !row.is_scope() || row.is_watched());
        let locals = locals
            .skip(1)
            .take_while(|row| !row.is_scope())
            .filter(|row| row.depth == 1);
        let lines = function(&tab.text, line, &frame.name);
        notes(&tab.text, lines, locals)
    }
}

/// The lines from the head of the function with this name to `line`, which is not one of them.
fn function(text: &str, line: usize, name: &str) -> Range<usize> {
    let name = name.split(['(', '<']).next().unwrap_or_default();
    let name = name.rsplit([':', '.', '>']).next().unwrap_or_default();
    let blocks = blocks(text);
    let around = blocks
        .iter()
        .filter(|block| block.header < line && line <= block.last);
    let lines: Vec<&str> = text.lines().collect();
    let call = format!("{name}(");
    let named = around.clone().filter(|block| {
        let head = lines.get(block.header);
        let named = |head: &&str| head.contains(&call) || has_word(head, name);
        !name.is_empty() && head.is_some_and(named)
    });
    let start = named.map(|block| block.header).max();
    let outermost = || around.map(|block| block.header).min();
    start.or_else(outermost).unwrap_or(0)..line
}

/// Each variable is after the last line with its name.
fn notes<'a>(
    text: &str,
    lines: Range<usize>,
    variables: impl Iterator<Item = &'a Variable>,
) -> Vec<(usize, String)> {
    let code: Vec<&str> = text.lines().skip(lines.start).take(lines.len()).collect();
    let mut notes: Vec<(usize, String)> = Vec::new();
    for variable in variables.filter(|variable| is_short(variable)) {
        let at = code.iter().rposition(|line| has_word(line, &variable.name));
        let Some(at) = at.map(|at| lines.start + at) else {
            continue;
        };
        let note = format!("{} = {}", variable.name, cut(&variable.value));
        match notes.iter_mut().find(|(line, _)| *line == at) {
            Some((_, others)) => {
                others.push_str("   ");
                others.push_str(&note);
            }
            None => notes.push((at, note)),
        }
    }
    notes
}

/// Objects say little in a line, such as only their address.
fn is_short(variable: &Variable) -> bool {
    let value = &variable.value;
    !value.is_empty()
        && !value.contains('\n')
        && (variable.reference == 0 || value.len() <= LONGEST && !value.contains("0x"))
        && !matches!(variable.name.as_str(), "self" | "this" | "$this")
}

fn cut(value: &str) -> String {
    if value.chars().count() <= LONGEST {
        return value.to_owned();
    }
    let mut short: String = value.chars().take(LONGEST - 1).collect();
    short.push('\u{2026}');
    short
}

/// Whether the code of a line has this name, and not as a part of another one or in a comment.
fn has_word(line: &str, name: &str) -> bool {
    let part = |character: char| character.is_alphanumeric() || character == '_';
    let comment = ["//", "#"].iter().filter_map(|mark| line.find(mark)).min();
    let code = &line[..comment.unwrap_or(line.len())];
    code.match_indices(name).any(|(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + name.len()..].chars().next();
        // A field or a method of something else is not the variable.
        !before.is_some_and(|character| part(character) || character == '.')
            // That is a function.
            && !after.is_some_and(|character| part(character) || character == '(')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "\
RATE = 1.23

class Cart:
    def total(self, discount):  # discount and total
        total = sum(self.items)
        for item in self.items:
            total = total + item
            print(item)
        return total * discount
";

    fn variable(name: &str, value: &str, reference: i64) -> Variable {
        Variable {
            name: name.into(),
            value: value.into(),
            kind: String::new(),
            reference,
            parent: 1,
            depth: 1,
            expanded: false,
            place: name.into(),
            changed: false,
            expression: None,
            code: None,
            failed: false,
        }
    }

    #[test]
    fn a_value_is_after_the_last_line_with_its_name() {
        assert_eq!(function(CODE, 7, "total"), 3..7);
        assert_eq!(function(CODE, 7, "shop::Cart::total(int)"), 3..7);
        assert_eq!(function(CODE, 0, "<module>"), 0..0);
        let long = "x".repeat(50);
        let variables = [
            variable("self", "Cart", 2),
            variable("discount", "0.15", 0),
            variable("total", "214.5", 0),
            variable("item", "50", 0),
            variable("items", "[1, 2]", 3),
            variable("RATE", &long, 0),
        ];
        let found = notes(CODE, 3..7, variables.iter());
        let found: Vec<_> = found
            .iter()
            .map(|(at, note)| (*at, note.as_str()))
            .collect();
        assert_eq!(
            found,
            [(3, "discount = 0.15"), (6, "total = 214.5   item = 50")]
        );
        let call = [variable("total", "1", 0)];
        assert!(notes(CODE, 3..4, call.iter()).is_empty(), "a function");
        assert!(
            notes(CODE, 0..2, variables.iter())[0]
                .1
                .ends_with("x\u{2026}")
        );
    }
}
