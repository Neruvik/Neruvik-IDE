//! Suggestions for a quoted token in an unfinished search request.
use crate::button::ActionButton;
use crate::pal;
use egui::{
    Rect, ScrollArea, Ui, UiBuilder,
    text::{CCursor, CCursorRange},
    text_edit::TextEditOutput,
    vec2,
};
use serde_json::Value;
use std::ops::Range;

/// How high the row of suggestions is.
const STRIP: f32 = 32.0;

#[derive(Default)]
pub(super) struct Mapping {
    index: String,
    fields: Vec<String>,
}

impl Mapping {
    pub(super) fn new(index: &str, mappings: &Value) -> Self {
        let mut fields = Vec::new();
        collect(&mut fields, "", mappings);
        Self {
            index: index.into(),
            fields,
        }
    }

    pub(super) fn fields(&self, target: &str) -> &[String] {
        if target.split(',').map(str::trim).any(|name| {
            name == "*"
                || name == self.index
                || (name.contains('*') && crate::search::glob(name, &self.index))
        }) {
            &self.fields
        } else {
            &[]
        }
    }
}

fn collect(fields: &mut Vec<String>, parent: &str, mapping: &Value) {
    for key in ["properties", "fields"] {
        if let Some(properties) = mapping[key].as_object() {
            for (field, child) in properties {
                let name = format!("{parent}{field}");
                collect(fields, &format!("{name}."), child);
                fields.push(name);
            }
        }
    }
}

struct Token<'a> {
    range: Range<usize>,
    choices: Vec<&'a str>,
}

// Track enclosing object keys instead of requiring a complete, parseable request.
// Arrays keep their parent's context (for example bool.must).
fn token<'a>(body: &str, cursor: usize, fields: &'a [String]) -> Option<Token<'a>> {
    let end = crate::byte_at(body, cursor);
    let mut stack = Vec::new();
    let mut key = "";
    let mut start = None;
    let mut escaped = false;
    for (i, c) in body[..end].char_indices() {
        if let Some(offset) = start {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                key = &body[offset..i];
                start = None;
            }
        } else {
            match c {
                '"' => start = Some(i + 1),
                '{' => stack.push(std::mem::take(&mut key)),
                '}' => {
                    stack.pop();
                }
                ',' => key = "",
                _ => {}
            }
        }
    }
    let start = start?;
    let prefix = &body[start..end];
    if prefix.is_empty() || prefix.contains(['\\', '\n']) {
        return None;
    }
    let before = body[..start - 1].trim_end();
    let parent = *stack.last()?;
    let mut choices = Vec::new();
    let matching_fields = fields
        .iter()
        .map(String::as_str)
        .filter(|name| name.starts_with(prefix))
        .take(9);
    if before.ends_with(':') && key == "field" {
        choices.extend(matching_fields);
    } else if before.ends_with(['{', ',']) {
        let keys: &[&str] = match parent {
            "" => &[
                "query",
                "size",
                "from",
                "sort",
                "_source",
                "aggs",
                "highlight",
                "track_total_hits",
                "post_filter",
            ],
            "query" | "post_filter" | "must" | "must_not" | "should" | "filter" => &[
                "match",
                "match_all",
                "match_phrase",
                "term",
                "terms",
                "range",
                "bool",
                "exists",
                "prefix",
                "wildcard",
            ],
            "bool" => &[
                "must",
                "must_not",
                "should",
                "filter",
                "minimum_should_match",
            ],
            "exists" => &["field"],
            "term" | "terms" | "match" | "match_phrase" | "range" | "prefix" | "wildcard"
            | "sort" => {
                choices.extend(matching_fields);
                &[]
            }
            _ => &[],
        };
        choices.extend_from_slice(keys);
    }
    let suffix = body[end..]
        .find(|c: char| !c.is_alphanumeric() && !"_-.".contains(c))
        .unwrap_or(body.len() - end);
    let range = start..end + suffix;
    choices.retain(|name| name.starts_with(prefix) && *name != &body[range.clone()]);
    choices.truncate(8);
    (!choices.is_empty()).then_some(Token { range, choices })
}

fn insert(body: &mut String, range: Range<usize>, name: &str) -> usize {
    let quoted = Value::String(name.into()).to_string();
    let replacement = &quoted[1..quoted.len() - 1];
    let cursor = body[..range.start].chars().count() + replacement.chars().count();
    body.replace_range(range, replacement);
    cursor
}

/// Draws the suggestions at the bottom of `area`, which has the editor.
pub(super) fn show(
    ui: &mut Ui,
    mut edit: TextEditOutput,
    body: &mut String,
    fields: &[String],
    area: Rect,
) {
    ui.ctx()
        .accesskit_node_builder(edit.response.id, |node| node.set_label("Query DSL"));
    let Some(caret) = edit
        .state
        .cursor
        .char_range()
        .filter(CCursorRange::is_empty)
    else {
        return;
    };
    let Some(token) = token(body, caret.primary.index.into(), fields) else {
        return;
    };
    let strip = area.with_min_y(area.bottom() - STRIP);
    ui.painter().rect_filled(strip, 0.0, pal().panel);
    let place = UiBuilder::new().max_rect(strip.shrink2(vec2(10.0, 4.0)));
    let choices = token.choices;
    let list = ui.scope_builder(place, |ui| {
        let list = ScrollArea::horizontal().id_salt("es-suggestions");
        let list = list.auto_shrink([false, true]).show(ui, |ui| {
            let button = |ui: &mut Ui, name| ui.add(ActionButton::secondary(name).row());
            ui.horizontal(|ui| choices.into_iter().find(|name| button(ui, *name).clicked()))
        });
        list.inner.inner
    });
    let selected = list.inner;
    if let Some(name) = selected {
        let cursor = insert(body, token.range, name);
        edit.state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
        edit.state.store(ui.ctx(), edit.response.id);
        edit.response.request_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nested_fields_respect_the_target_and_replace_only_the_token() {
        let mapping = Mapping::new(
            "products",
            &json!({"properties":{"user":{"properties":{"name":{"fields":{"raw":{"type":"keyword"}}}}}}}),
        );
        let mut body =
            r#"{"_source":"Żółć","query":{"bool":{"must":[{"term":{"user.naX":"Ada"}}]}}}"#
                .to_owned();
        let cursor = body.split_once('X').expect("cursor").0.chars().count();
        assert!(token(&body, cursor, mapping.fields("logs")).is_none());
        assert_eq!(mapping.fields("logs,prod*"), mapping.fields("products"));
        assert_eq!(mapping.fields("prod-*,other"), &[] as &[String]);
        let item = token(&body, cursor, mapping.fields("products")).expect("field");
        assert!(item.choices.contains(&"user.name.raw"));
        let pos = insert(&mut body, item.range, "user.name");
        assert_eq!(body.chars().nth(pos), Some('"'));
        assert!(body.contains(r#""user.name":"Ada""#));
    }

    #[test]
    fn keys_depend_on_enclosing_objects_and_skip_free_text() {
        for (text, expected) in [
            (r#"{"qu"#, "query"),
            (r#"{"query":{"ma"#, "match"),
            (r#"{"query":{"bool":{"mu"#, "must"),
        ] {
            assert!(
                token(text, text.len(), &[])
                    .expect("key")
                    .choices
                    .contains(&expected)
            );
        }
        let text = r#"{"query":{"match":{"name":"qu"#;
        assert!(token(text, text.len(), &[]).is_none());
    }
}
