//! `GRAPHQL` requests: the body of the request is a query, optionally followed by a JSON
//! object with its variables, and it goes out as a `POST` with `{"query": …, "variables": …}`.
//!
//! Nothing here touches the editor or the network, so the module can move into a plugin.

use serde_json::{Map, Value, json};

/// The query and variables of a request body: `query` is the text before the last blank
/// line when the text after it is a JSON object, and the whole text otherwise.
///
/// # Errors
///
/// Fails when the text after the last blank line looks like variables (a `{` followed by a
/// string or a `}`, which a GraphQL query never starts with) but is not a JSON object.
pub(super) fn split(text: &str) -> Result<(String, Option<Map<String, Value>>), String> {
    let text = text.trim();
    let Some((query, tail)) = last_chunk(text) else {
        return Ok((text.to_owned(), None));
    };
    let tail = tail.trim();
    let looks_like_json = tail
        .strip_prefix('{')
        .is_some_and(|rest| rest.trim_start().starts_with(['"', '}']));
    if !looks_like_json || query.trim().is_empty() {
        return Ok((text.to_owned(), None));
    }
    match serde_json::from_str::<Value>(tail) {
        Ok(Value::Object(variables)) => Ok((query.trim().to_owned(), Some(variables))),
        Ok(_) => Err(t!("http.graphql.variables", error = "not an object").into_owned()),
        Err(error) => Err(t!("http.graphql.variables", error = error).into_owned()),
    }
}

/// The text before and after the last blank line (a line with nothing but spaces).
fn last_chunk(text: &str) -> Option<(&str, &str)> {
    let mut end_of_blank = None;
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if line.trim().is_empty() {
            end_of_blank = Some((start, start + line.len()));
        }
        start += line.len();
    }
    end_of_blank.map(|(blank, after)| (&text[..blank], &text[after..]))
}

/// The JSON body of a request: the query and, when there are any, its variables.
pub(super) fn payload(query: &str, variables: Option<Map<String, Value>>) -> Vec<u8> {
    let mut body = json!({ "query": query });
    if let Some(variables) = variables {
        body["variables"] = Value::Object(variables);
    }
    body.to_string().into_bytes()
}

/// Whether the document holds a `subscription`, which needs the `graphql-transport-ws`
/// protocol and is refused: a `WEBSOCKET` request sends plain messages only.
pub(super) fn has_subscription(query: &str) -> bool {
    let mut depth = 0_usize;
    let mut chars = query.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '#' => while chars.next_if(|(_, next)| *next != '\n').is_some() {},
            '"' => skip_string(query, &mut chars),
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 && c.is_ascii_alphabetic() => {
                let word = word_at(query, at);
                if word == "subscription" {
                    return true;
                }
                for _ in 1..word.len() {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    false
}

fn word_at(text: &str, at: usize) -> &str {
    let rest = &text[at..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    &rest[..end]
}

/// Moves past the string whose opening quote was just read; block strings (`"""`) too.
fn skip_string(text: &str, chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>) {
    let block = chars
        .peek()
        .is_some_and(|(at, _)| text[*at..].starts_with("\"\""));
    if block {
        chars.next();
        chars.next();
        while let Some((at, _)) = chars.next() {
            if text[at..].starts_with("\"\"\"") {
                chars.next();
                chars.next();
                return;
            }
        }
        return;
    }
    let mut escaped = false;
    for (_, c) in chars.by_ref() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return,
            _ => {}
        }
    }
}

/// The errors of a GraphQL response, for the banner above the body.
#[derive(Debug, PartialEq, Eq)]
pub struct Errors {
    pub count: usize,
    /// The message of the first error.
    pub message: String,
    /// The lines of the pretty-printed body that make up the `errors` member.
    pub lines: std::ops::Range<usize>,
}

/// The `errors` of a response body that is the pretty-printed JSON object of a GraphQL
/// response; none when there are none.
pub fn errors(body: &str) -> Option<Errors> {
    let value: Value = serde_json::from_str(body).ok()?;
    let list = value.get("errors")?.as_array().filter(|l| !l.is_empty())?;
    let message = list[0]
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let lines: Vec<&str> = body.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.starts_with("  \"errors\""))?;
    let end = lines[start..]
        .iter()
        .skip(1)
        .position(|line| line.starts_with("  ") && !line.starts_with("   "))
        .map_or(lines.len(), |found| start + 1 + found + 1);
    Some(Errors {
        count: list.len(),
        message,
        lines: start..end.min(lines.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_with_variables_is_split_at_the_last_blank_line() {
        let text =
            "query Project($id: ID!) {\n  project(id: $id) { name }\n}\n\n{ \"id\": \"42\" }\n";
        let (query, variables) = split(text).expect("a query");
        assert!(
            query.starts_with("query Project") && query.ends_with('}'),
            "{query}"
        );
        assert_eq!(variables, json!({"id": "42"}).as_object().cloned());
    }

    #[test]
    fn a_query_without_variables_stays_whole_even_when_it_has_blank_lines() {
        let text = "fragment F on A { a }\n\n{ viewer { ...F } }";
        let (query, variables) = split(text).expect("a query");
        assert_eq!(query, text);
        assert_eq!(variables, None);
        assert_eq!(split("{ viewer }").expect("a query").1, None);
    }

    #[test]
    fn variables_that_are_not_an_object_are_an_error() {
        let error = split("query { a }\n\n{ \"id\": }").unwrap_err();
        assert!(error.contains("ariables"), "{error}");
        assert!(split("query { a }\n\n{}").expect("empty").1.is_some());
    }

    #[test]
    fn the_payload_has_the_query_and_only_given_variables() {
        let body: Value = serde_json::from_slice(&payload("{ a }", None)).expect("json");
        assert_eq!(body, json!({"query": "{ a }"}));
        let vars = json!({"x": 1}).as_object().cloned();
        let body: Value = serde_json::from_slice(&payload("{ a }", vars)).expect("json");
        assert_eq!(body, json!({"query": "{ a }", "variables": {"x": 1}}));
    }

    #[test]
    fn a_subscription_is_found_but_a_field_or_string_with_that_name_is_not() {
        assert!(has_subscription("subscription S { a }"));
        assert!(has_subscription("query Q { a }\nsubscription { b }"));
        assert!(!has_subscription("query { subscription { id } }"));
        assert!(!has_subscription(
            "# subscription\nquery { a(x: \"subscription\") }"
        ));
        assert!(!has_subscription("query subscriptions { a }"));
    }

    #[test]
    fn the_errors_member_is_found_in_a_pretty_printed_response() {
        let body = serde_json::to_string_pretty(&json!({
            "data": {"project": null},
            "errors": [{"message": "Cannot read field owner", "path": ["project"]}],
            "extensions": {"a": 1}
        }))
        .expect("json");
        let found = errors(&body).expect("errors");
        assert_eq!(found.count, 1);
        assert_eq!(found.message, "Cannot read field owner");
        let shown: Vec<&str> = body.lines().collect();
        assert!(shown[found.lines.start].starts_with("  \"errors\""));
        assert_eq!(shown[found.lines.end - 1].trim(), "],");
        assert_eq!(errors("{\"data\": {}}"), None);
        assert_eq!(errors("{\"errors\": []}"), None);
        assert_eq!(errors("not json"), None);
    }

    /// The scopes the grammar gives to `word`, found in `text`.
    fn scopes_of(text: &str, word: &str) -> Vec<String> {
        use syntect::{
            easy::ScopeRangeIterator,
            parsing::{ParseState, Scope, ScopeStack},
        };
        let set = crate::http::GRAMMAR.set();
        let syntax = set
            .find_syntax_by_scope(Scope::new("source.http").expect("a scope"))
            .expect("the HTTP grammar");
        let mut state = ParseState::new(syntax);
        let mut stack = ScopeStack::new();
        for line in text.split_inclusive('\n') {
            let ops = state.parse_line(line, set).expect("a parsed line");
            for (range, op) in ScopeRangeIterator::new(&ops, line) {
                stack.apply(op).expect("a scope operation");
                if line[range].trim() == word {
                    return stack.as_slice().iter().map(ToString::to_string).collect();
                }
            }
        }
        Vec::new()
    }

    #[test]
    fn the_grammar_colors_the_request_line_the_query_and_the_variables() {
        let text = "GRAPHQL http://a.test/g\nX-A: b\n\nquery P($id: ID!) {\n  project(id: $id) { name }\n}\n\n{ \"id\": \"42\" }\n\n### Next\nGET http://a.test/x\n";
        let has = |word: &str, scope: &str| scopes_of(text, word).iter().any(|s| s.contains(scope));
        assert!(has("GRAPHQL", "entity.name.tag.method.http"));
        assert!(has("query", "keyword.control.graphql"));
        assert!(has("$id", "variable.other.graphql"));
        assert!(has("ID", "storage.type.graphql"));
        assert!(has("\"id\"", "entity.name.function.key.http"));
        assert!(has("\"42\"", "string.quoted.double.http"));
        // The next request is read as a request again.
        assert!(has("GET", "entity.name.tag.method.http"));
    }
}
