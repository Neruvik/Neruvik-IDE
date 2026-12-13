//! Problems that a feature finds in the open file, shown in the Problems tab.
//!
//! A feature lists the problems of a document by writing a [`Provider`] and adding it to
//! [`PROVIDERS`], as the gutter does for its marks (see [`crate::gutter`]). The list of the
//! open file is kept with the language servers' diagnostics, so the Problems tab, the
//! counts in the status bar and the underlines in the editor all show it without knowing
//! which feature it came from.

use crate::{App, Document, language};
use serde_json::{Value, json};
use std::ops::Range;
use url::Url;

/// What a problem offers to do about itself, with the argument to do it with.
#[derive(Clone)]
pub(crate) struct Fix {
    pub label: String,
    pub argument: String,
    pub run: fn(&mut App, &str),
}

/// One problem in the text of a document.
#[derive(Clone)]
pub(crate) struct Problem {
    /// The characters it covers; empty for a problem of the whole file.
    pub range: Range<usize>,
    /// 1 for an error, 2 for a warning, as in the Language Server Protocol.
    pub severity: u8,
    pub message: String,
    /// What to show under the message instead of its place in the file.
    pub detail: Option<String>,
    /// What can be done about it, as buttons on its row.
    pub fixes: Vec<Fix>,
}

/// What a feature found in one document.
#[derive(Default)]
pub(crate) struct Report {
    pub problems: Vec<Problem>,
    /// What the problems depend on, such as the environment, for the summary line.
    pub context: Option<String>,
}

/// Lists the problems of one document.
pub(crate) type Provider = fn(&App, &Document) -> Report;

/// Everything that reports problems: the name shown before each message, and its provider.
const PROVIDERS: &[(&str, Provider)] = &[("HTTP", crate::http::problems)];

/// The problems of the open file, as the last frame found them.
#[derive(Default)]
pub(crate) struct Reported {
    uri: Option<Url>,
    lists: Vec<(&'static str, Vec<Problem>)>,
    contexts: Vec<String>,
}

impl Reported {
    /// The problem with this source and message, when a feature of the app reported it.
    pub fn find(&self, uri: &Url, source: &str, message: &str) -> Option<&Problem> {
        if self.uri.as_ref() != Some(uri) {
            return None;
        }
        self.lists
            .iter()
            .filter(|(name, _)| *name == source)
            .flat_map(|(_, problems)| problems)
            .find(|problem| problem.message == message)
    }

    /// What the problems of the open file depend on, one text for each feature that has one.
    pub fn contexts(&self) -> &[String] {
        &self.contexts
    }
}

fn same(left: &[(&'static str, Vec<Problem>)], right: &[(&'static str, Vec<Problem>)]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|((a, x), (b, y))| {
            a == b
                && x.len() == y.len()
                && x.iter().zip(y).all(|(x, y)| {
                    (&x.range, x.severity, &x.message) == (&y.range, y.severity, &y.message)
                })
        })
}

/// The diagnostic the Problems tab and the editor read.
fn diagnostic(text: &str, source: &str, problem: &Problem) -> Value {
    let at = |chars| {
        let position = language::position(text, chars);
        json!({"line": position.line, "character": position.character})
    };
    json!({
        "range": {"start": at(problem.range.start), "end": at(problem.range.end)},
        "severity": problem.severity,
        "source": source,
        "message": problem.message,
    })
}

impl App {
    /// Asks every provider about the open file and hands the answer to the diagnostics.
    pub(crate) fn refresh_problems(&mut self) {
        let found = self.active_problems();
        let uri = found.as_ref().map(|(uri, _, _, _)| uri.clone());
        let contexts = found.as_ref().map(|(_, _, _, contexts)| contexts.clone());
        if self.diagnostics.reported.uri == uri
            && found
                .as_ref()
                .is_none_or(|(_, lists, _, _)| same(&self.diagnostics.reported.lists, lists))
        {
            if let Some(contexts) = contexts {
                self.diagnostics.reported.contexts = contexts;
            }
            return;
        }
        if let Some(old) = self.diagnostics.reported.uri.take() {
            for (source, _) in PROVIDERS {
                self.diagnostics.replace(old.clone(), source, Vec::new());
            }
        }
        let Some((uri, lists, values, contexts)) = found else {
            self.diagnostics.reported = Reported::default();
            return;
        };
        for (source, values) in values {
            self.diagnostics.replace(uri.clone(), source, values);
        }
        self.diagnostics.reported = Reported {
            uri: Some(uri),
            lists,
            contexts,
        };
    }

    #[expect(
        clippy::type_complexity,
        reason = "the answer of every provider and the diagnostics made from it"
    )]
    fn active_problems(
        &self,
    ) -> Option<(
        Url,
        Vec<(&'static str, Vec<Problem>)>,
        Vec<(&'static str, Vec<Value>)>,
        Vec<String>,
    )> {
        let tab = self.active.and_then(|index| self.tabs.get(index))?;
        if tab.external() {
            return None;
        }
        let uri = language::uri(&self.workspace.as_ref()?.root().join(&tab.relative)).ok()?;
        let mut lists = Vec::new();
        let mut values = Vec::new();
        let mut contexts = Vec::new();
        for (source, provider) in PROVIDERS {
            let Report { problems, context } = provider(self, tab);
            contexts.extend(context);
            values.push((
                *source,
                problems
                    .iter()
                    .map(|problem| diagnostic(&tab.text, source, problem))
                    .collect(),
            ));
            lists.push((*source, problems));
        }
        Some((uri, lists, values, contexts))
    }
}
