//! `xpath(xml, expression)` for scripts.

use serde_json::{Value, json};
use sxd_document::parser;
use sxd_xpath::{Value as Found, evaluate_xpath};

/// The result of `expression` on `xml`, as JSON: a list of strings for a set of nodes, and
/// a string, a number or a boolean for the other kinds of result.
///
/// # Errors
///
/// Fails when the text is not XML or the expression is not valid `XPath`.
pub fn evaluate(xml: &str, expression: &str) -> Result<String, String> {
    let package = parser::parse(xml).map_err(|error| format!("not XML: {error}"))?;
    let document = package.as_document();
    let value = evaluate_xpath(&document, expression)
        .map_err(|error| format!("XPath {expression}: {error}"))?;
    let json = match value {
        Found::Nodeset(nodes) => {
            let mut nodes = nodes.document_order();
            nodes.dedup();
            Value::Array(
                nodes
                    .into_iter()
                    .map(|node| Value::String(node.string_value()))
                    .collect(),
            )
        }
        Found::String(text) => Value::String(text),
        Found::Number(number) => json!(number),
        Found::Boolean(flag) => Value::Bool(flag),
    };
    Ok(json.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = "<root><item id=\"1\">a</item><item id=\"2\">b</item></root>";

    #[test]
    fn node_sets_scalars_and_errors() {
        assert_eq!(evaluate(XML, "//item").as_deref(), Ok("[\"a\",\"b\"]"));
        assert_eq!(
            evaluate(XML, "string(//item[@id='2'])").as_deref(),
            Ok("\"b\"")
        );
        assert_eq!(evaluate(XML, "count(//item)").as_deref(), Ok("2.0"));
        assert_eq!(evaluate(XML, "boolean(//nope)").as_deref(), Ok("false"));
        assert!(evaluate("<a>", "//a").is_err());
        assert!(evaluate(XML, "//[").is_err());
    }
}
