//! Built-in declarations and language-server completions share the editor's popup.

use super::{App, Document, byte_at, documentation, language, phpdoc, server_error};
use serde::Deserialize;
use serde_json::{Value, json};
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
    phpdoc_tags(&tab.text, tab.view.cursor)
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

/// The documentation of one suggestion, asked for or received.
#[derive(Debug)]
pub(super) struct Documented {
    index: usize,
    /// The id of the `completionItem/resolve` that is not answered yet.
    asked: Option<u64>,
    /// Empty while nothing is known and when there is nothing.
    pub(super) parts: Vec<documentation::Part>,
}

/// The signature and the documentation an item carries; nothing without documentation.
fn item_parts(item: &Value) -> Vec<documentation::Part> {
    let Some(documentation) = documentation::item_documentation(&item["documentation"]) else {
        return Vec::new();
    };
    let detail = item["detail"]
        .as_str()
        .filter(|detail| !detail.is_empty())
        .map(|detail| documentation::Part::Plain(detail.to_owned()));
    detail.into_iter().chain([documentation]).collect()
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
        let cursor = byte_at(&tab.text, tab.view.cursor);
        let line = tab.text[..cursor].rsplit('\n').next()?;
        let prefix = line.trim_start_matches([' ', '\t']);
        let declaration = declarations
            .iter()
            .find(|declaration| !prefix.is_empty() && declaration.keyword.starts_with(prefix))?;
        if !tab.text[cursor..].split('\n').next()?.trim().is_empty() {
            return None;
        }
        let start = tab.view.cursor - prefix.len();
        if tab.view.highlight.as_ref().is_some_and(|highlight| {
            let displayed = tab.view.folds.display_text().unwrap_or(&tab.text);
            highlight.in_comment_or_string(displayed, tab.view.folds.to_display(start))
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
        let start = tab.view.cursor - self.prefix.len() + self.declaration.keyword.len() + 1;
        start..start + "name".len()
    }
}

impl App {
    /// Whether the caret is in a PHP doc comment, where nothing is offered unasked.
    pub(super) fn completion_is_silenced(&self) -> bool {
        self.active
            .map(|index| &self.tabs[index])
            .is_some_and(|tab| {
                phpdoc::is_php(&tab.relative)
                    && phpdoc::silences_completion(&tab.text, tab.view.cursor)
            })
    }

    /// Gets the documentation of the selected suggestion, from the item or its server.
    pub(super) fn document_selected(&mut self) {
        let Some(completion) = self.editor_view().map(|view| &view.completion) else {
            return;
        };
        let index = completion.index;
        let documented = completion.documented.as_ref();
        if documented.is_some_and(|documented| documented.index == index) {
            return;
        }
        let mut documented = Documented {
            index,
            asked: None,
            parts: Vec::new(),
        };
        if let Some(Item::Server(item)) = completion.items.get(index) {
            documented.parts = item_parts(item);
            if documented.parts.is_empty() {
                let item = item.clone();
                documented.asked = self.resolve(&item);
            }
        }
        if let Some(view) = self.editor_view_mut() {
            view.completion.documented = Some(documented);
        }
    }

    /// Asks the items' server for what it left out of `item`, when it can tell.
    fn resolve(&mut self, item: &Value) -> Option<u64> {
        let server = &self.tabs[self.active?].view.completion.server;
        let client = self.clients.get_mut(server)?;
        if client.capabilities["completionProvider"]["resolveProvider"] != true {
            return None;
        }
        let id = self.next_id;
        let request = json!({"id": id, "method": "completionItem/resolve", "params": item});
        if let Err(error) = client.send(request) {
            self.status = error.to_string();
            return None;
        }
        self.next_id += 1;
        Some(id)
    }

    /// Takes the reply about the suggestion still selected in the same list; false for any
    /// other message.
    pub(super) fn item_resolved(&mut self, server: &str, id: u64, message: &Value) -> bool {
        let documented = self
            .editor_view_mut()
            .map(|view| &mut view.completion)
            .filter(|completion| completion.server == server)
            .and_then(|completion| completion.documented.as_mut());
        let Some(documented) = documented.filter(|documented| documented.asked == Some(id)) else {
            return false;
        };
        documented.asked = None;
        documented.parts = item_parts(&message["result"]);
        if let Some(error) = message.get("error") {
            self.status = server_error(error);
        }
        true
    }

    /// Whether Enter would write a whole doc block where the caret is.
    pub(super) fn enter_writes_block(&self, ctx: &egui::Context) -> bool {
        self.editor_view()
            .is_some_and(|view| !view.carets.is_multi())
            && self.selected_text(ctx).is_none()
            && self
                .active
                .map(|index| &self.tabs[index])
                .is_some_and(|tab| {
                    phpdoc::is_php(&tab.relative)
                        && phpdoc::writes_block(&tab.text, tab.view.cursor)
                })
    }
}

/// How many characters at the end of `before` the `replacement` of a suggestion without a
/// range takes the place of.
fn typed_length(before: &str, replacement: &str) -> usize {
    // A tag such as `@param` comes with its `@`, so the typed one is replaced too.
    let tag_start = before.trim_end_matches(phpdoc::is_tag_char);
    if tag_start.ends_with('@') {
        let tag = &before[tag_start.len()..];
        if replacement.starts_with('@') {
            return tag.chars().count() + 1;
        }
        // The name alone still replaces all of what is typed of it.
        if replacement.starts_with(tag) {
            return tag.chars().count();
        }
    }
    before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .count()
}

fn apply_server(tab: &mut Document, item: &Value) -> usize {
    let cursor = byte_at(&tab.text, tab.view.cursor);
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
    let fallback = (
        tab.view.cursor - typed_length(&tab.text[..cursor], replacement),
        tab.view.cursor,
    );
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
}
