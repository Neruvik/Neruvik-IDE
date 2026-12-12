//! Built-in declarations and language-server completions share the editor's popup.

use super::{Document, byte_at, language};
use serde::Deserialize;
use serde_json::Value;
use std::ops::Range;

/// A suggestion displayed and accepted through the same editor controls.
#[derive(Debug)]
pub(super) enum Item {
    Syntax(Syntax),
    Server(Value),
    Local(Local),
}

/// A suggestion that a built-in feature computed from the text, such as the methods and
/// headers of a `.http` file.
#[derive(Debug)]
pub(crate) struct Local {
    pub label: String,
    pub detail: String,
    /// The LSP completion kind that picks the icon.
    pub kind: u64,
    /// The characters of the text, counted from its start, that `insert` replaces.
    pub replace: Range<usize>,
    pub insert: String,
}

/// Lists the suggestions at a document's caret.
pub(crate) type Provider = fn(&crate::App, &Document) -> Vec<Local>;

/// Everything that suggests from the text without a language server; a feature adds
/// its provider here.
const PROVIDERS: &[Provider] = &[crate::http::completions];

/// The suggestions of every provider at the caret.
pub(super) fn local_items(app: &crate::App, tab: &Document) -> Vec<Item> {
    PROVIDERS
        .iter()
        .flat_map(|provider| provider(app, tab))
        .map(Item::Local)
        .collect()
}

impl Item {
    /// The popup's label, detail text and completion kind.
    pub(super) fn presentation(&self) -> (&str, &str, Option<u64>) {
        match self {
            Self::Syntax(syntax) => {
                let declaration = syntax.declaration;
                (
                    declaration.keyword,
                    declaration.text,
                    Some(declaration.kind),
                )
            }
            Self::Local(local) => (&local.label, &local.detail, Some(local.kind)),
            Self::Server(item) => {
                let label = item["label"].as_str().unwrap_or_default();
                let detail = item["detail"]
                    .as_str()
                    .or_else(|| item["labelDetails"]["description"].as_str())
                    .unwrap_or_default();
                (label, detail, item["kind"].as_u64())
            }
        }
    }

    /// Apply the suggestion and return a selection in character offsets.
    pub(super) fn apply(&self, tab: &mut Document) -> Range<usize> {
        match self {
            Self::Syntax(syntax) => syntax.apply(tab),
            Self::Server(item) => {
                let cursor = apply_server(tab, item);
                cursor..cursor
            }
            Self::Local(local) => {
                let start = byte_at(&tab.text, local.replace.start);
                let end = byte_at(&tab.text, local.replace.end);
                tab.text.replace_range(start..end, &local.insert);
                let cursor = local.replace.start + local.insert.chars().count();
                cursor..cursor
            }
        }
    }
}

#[derive(Debug)]
struct Declaration {
    keyword: &'static str,
    /// Starts with the keyword followed by the editable placeholder `name`.
    text: &'static str,
    kind: u64,
}

const LET: Declaration = Declaration {
    keyword: "let",
    text: "let name = 0;",
    kind: 6,
};

/// A built-in declaration matched against the current caret's prefix.
#[derive(Debug)]
pub(super) struct Syntax {
    declaration: &'static Declaration,
    prefix: Range<usize>,
}

impl Syntax {
    /// Look for a declaration keyword at the start of the caret's line, after indentation.
    pub(super) fn at_caret(tab: &Document) -> Option<Self> {
        let declarations: &[Declaration] = match language::server(&tab.relative)?.0 {
            "rust" => &[
                LET,
                Declaration {
                    keyword: "fn",
                    text: "fn name() {}",
                    kind: 3,
                },
            ],
            "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => &[
                LET,
                Declaration {
                    keyword: "function",
                    text: "function name() {}",
                    kind: 3,
                },
            ],
            "go" => &[
                Declaration {
                    keyword: "var",
                    text: "var name = 0",
                    kind: 6,
                },
                Declaration {
                    keyword: "func",
                    text: "func name() {}",
                    kind: 3,
                },
            ],
            _ => return None,
        };
        let cursor = byte_at(&tab.text, tab.cursor);
        let line = tab.text[..cursor].rsplit('\n').next()?;
        let prefix = line.trim_start_matches([' ', '\t']);
        let declaration = declarations
            .iter()
            .find(|declaration| !prefix.is_empty() && declaration.keyword.starts_with(prefix))?;
        if !tab.text[cursor..].split('\n').next()?.trim().is_empty() {
            return None;
        }
        let start = tab.cursor - prefix.len();
        if tab.highlight.as_ref().is_some_and(|highlight| {
            let displayed = tab.view.display_text().unwrap_or(&tab.text);
            highlight.in_comment_or_string(displayed, tab.view.to_display(start))
        }) {
            return None;
        }
        Some(Self {
            declaration,
            prefix: cursor - prefix.len()..cursor,
        })
    }

    fn apply(&self, tab: &mut Document) -> Range<usize> {
        tab.text
            .replace_range(self.prefix.clone(), self.declaration.text);
        let start = tab.cursor - self.prefix.len() + self.declaration.keyword.len() + 1;
        start..start + "name".len()
    }
}

fn apply_server(tab: &mut Document, item: &Value) -> usize {
    let cursor = byte_at(&tab.text, tab.cursor);
    let prefix = tab.text[..cursor]
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .count();
    let fallback = (tab.cursor - prefix, tab.cursor);
    let edit = &item["textEdit"];
    let range = |value: &Value| {
        language::Range::deserialize(value).ok().map(|range| {
            (
                language::offset(&tab.text, range.start),
                language::offset(&tab.text, range.end),
            )
        })
    };
    let replacement = edit["newText"]
        .as_str()
        .or_else(|| item["insertText"].as_str())
        .or_else(|| item["label"].as_str())
        .unwrap_or_default();
    let primary = range(&edit["range"])
        .or_else(|| range(&edit["replace"]))
        .unwrap_or(fallback);
    let mut edits = vec![(primary, replacement)];
    if let Some(extra) = item["additionalTextEdits"].as_array() {
        edits.extend(
            extra
                .iter()
                .filter_map(|edit| Some((range(&edit["range"])?, edit["newText"].as_str()?))),
        );
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.0));
    let mut cursor = primary.0 + replacement.chars().count();
    for ((start, end), text) in edits {
        if start > end {
            continue;
        }
        if end <= primary.0 && (start, end) != primary {
            cursor = cursor.saturating_sub(end - start) + text.chars().count();
        }
        let a = byte_at(&tab.text, start);
        let b = byte_at(&tab.text, end);
        tab.text.replace_range(a..b, text);
    }
    cursor
}
