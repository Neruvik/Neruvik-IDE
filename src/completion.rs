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
const PROVIDERS: &[Provider] = &[crate::http::completions, phpdoc];

fn phpdoc(_: &crate::App, tab: &Document) -> Vec<Local> {
    if tab.relative.extension().is_none_or(|ext| ext != "php") {
        return Vec::new();
    }
    phpdoc_tags(&tab.text, tab.cursor)
}

/// Only complete a tag at the start of a `PHPDoc` line, including an inline opening.
fn phpdoc_tags(text: &str, cursor: usize) -> Vec<Local> {
    let (before, after) = text.split_at(byte_at(text, cursor));
    let line = before
        .rsplit_once('\n')
        .map_or(before, |(_, line)| line)
        .trim_start();
    let Some(rest) = line.strip_prefix("/**").or_else(|| line.strip_prefix('*')) else {
        return Vec::new();
    };
    let prefix = rest.trim_start();
    if !prefix.starts_with('@') || !prefix[1..].bytes().all(|c| c.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let Some((head, body)) = before.rsplit_once("/**") else {
        return Vec::new();
    };
    if body.contains("*/")
        || !head
            .rsplit_once('\n')
            .map_or(head, |(_, line)| line)
            .trim()
            .is_empty()
    {
        return Vec::new();
    }

    let suffix = after.bytes().take_while(u8::is_ascii_alphabetic).count();
    [
        ("@param", "type $name"),
        ("@return", "type"),
        ("@var", "type $name"),
        ("@throws", "Exception"),
        ("@deprecated", "version"),
    ]
    .into_iter()
    .filter(|(tag, _)| tag.starts_with(prefix))
    .map(|(tag, detail)| Local {
        label: tag.into(),
        detail: detail.into(),
        kind: 14,
        replace: cursor - prefix.len()..cursor + suffix,
        insert: tag.into(),
    })
    .collect()
}

/// The suggestions of every provider at the caret.
pub(super) fn local_items(app: &crate::App, tab: &Document) -> Vec<Item> {
    PROVIDERS
        .iter()
        .flat_map(|provider| provider(app, tab))
        .map(Item::Local)
        .collect()
}

impl Item {
    /// LSP completion documentation can be a string or `MarkupContent`.
    pub(super) fn documentation(&self) -> Option<&str> {
        let Self::Server(item) = self else {
            return None;
        };
        let docs = &item["documentation"];
        docs.as_str()
            .or_else(|| docs["value"].as_str())
            .filter(|text| !text.trim().is_empty())
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn phpdoc_limits_replacements_to_the_tag() {
        let before = "/** Łódź 🦀\n * @pa";
        let text = format!("{before}ram string $name\n */");
        let items = phpdoc_tags(&text, before.chars().count());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].insert, "@param");
        assert_eq!(
            &text[byte_at(&text, items[0].replace.start)..byte_at(&text, items[0].replace.end)],
            "@param"
        );
        for (prefix, tag) in [("/** @r", "@return"), ("/**\n * @v", "@var")] {
            assert_eq!(phpdoc_tags(prefix, prefix.len())[0].insert, tag);
        }
        for prefix in [
            "/* @p",
            "/** */\n * @p",
            "// /**\n * @p",
            "/** email@p",
            "@p",
        ] {
            assert!(phpdoc_tags(prefix, prefix.len()).is_empty());
        }
    }

    #[test]
    fn completion_docs_accept_both_server_formats() {
        for docs in [
            json!("Summary"),
            json!({"kind":"markdown","value":"Summary"}),
        ] {
            let item = Item::Server(json!({"documentation":docs}));
            assert_eq!(item.documentation(), Some("Summary"));
        }
        assert_eq!(Item::Server(json!({})).documentation(), None);
    }
}
