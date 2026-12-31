//! Finds the statement under the cursor of an SQL file.

use super::Kind;
use super::completion::{Form, tokens};
use std::ops::Range;

/// The statement under the cursor, or the last one before it when there is none.
pub(super) fn statement_at(text: &str, cursor: usize, kind: Option<Kind>) -> String {
    range_at(text, cursor, kind).map_or_else(String::new, |range| text[range].to_owned())
}

/// The bytes of that statement, without the blank room around it. `cursor` counts characters.
pub(super) fn range_at(text: &str, cursor: usize, kind: Option<Kind>) -> Option<Range<usize>> {
    let cursor = crate::byte_at(text, cursor);
    let mut found = None;
    let mut start = 0;
    let mut filled = false;
    for token in tokens(text, kind) {
        match token.form {
            Form::Punctuation(';') => {
                let end = token.bytes.end;
                if filled {
                    found = Some(start..end);
                }
                if cursor <= end && found.is_some() {
                    return found.map(|range| trimmed(text, range));
                }
                start = end;
                filled = false;
            }
            // MySQL runs what is in such a comment.
            Form::Comment => filled |= token.text.starts_with("/*!"),
            _ => filled = true,
        }
    }
    if filled {
        found = Some(start..text.len());
    }
    found.map(|range| trimmed(text, range))
}

fn trimmed(text: &str, range: Range<usize>) -> Range<usize> {
    let part = &text[range.clone()];
    let start = range.end - part.trim_start().len();
    start..start + part.trim().len()
}

/// The statement that asks the server how it would carry out `sql`, without doing it. There is
/// none for several statements, or for one that has no plan.
pub(super) fn plan(sql: &str, kind: Kind) -> Option<String> {
    let mut first = None;
    let mut ended = false;
    for token in tokens(sql, Some(kind)) {
        match token.form {
            Form::Comment if token.text.starts_with("/*!") => return None,
            Form::Comment => {}
            // What follows would run.
            _ if ended => return None,
            Form::Punctuation(';') => ended = true,
            _ if first.is_none() => {
                let words = ["SELECT", "WITH", "INSERT", "UPDATE", "DELETE", "REPLACE"];
                if !words.iter().any(|word| token.keyword(word)) {
                    return None;
                }
                first = Some(token.bytes.start);
            }
            _ => {}
        }
    }
    let ask = match kind {
        Kind::Sqlite => "EXPLAIN QUERY PLAN",
        Kind::Postgres | Kind::Mysql => "EXPLAIN",
    };
    first.map(|start| format!("{ask} {}", &sql[start..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statement_under_cursor() {
        let at = |text: &str, cursor| statement_at(text, cursor, None);
        let text = "SELECT 1;\nSELECT ';' AS x;\n\nSELECT 3";
        assert_eq!(at(text, 2), "SELECT 1;");
        assert_eq!(at(text, 14), "SELECT ';' AS x;");
        assert_eq!(at(text, text.chars().count()), "SELECT 3");
        assert_eq!(at("SELECT 1;\n\n", 11), "SELECT 1;");
        assert_eq!(at("\n;", 0), "");
    }

    #[test]
    fn a_comment_does_not_divide_statements() {
        let text = "-- it's one; not two\nSELECT 1;\n-- the end";
        let first = "-- it's one; not two\nSELECT 1;";
        assert_eq!(statement_at(text, 0, None), first);
        // There is nothing to run in the comment at the end.
        assert_eq!(statement_at(text, text.len(), None), first);
    }

    #[test]
    fn a_plan_never_runs_what_follows() {
        let sqlite = |sql| plan(sql, Kind::Sqlite);
        assert_eq!(
            sqlite("-- all\nSELECT 1;").as_deref(),
            Some("EXPLAIN QUERY PLAN SELECT 1;")
        );
        assert_eq!(sqlite("SELECT 1; DROP TABLE a"), None);
        assert_eq!(sqlite("ANALYZE"), None);
        assert_eq!(
            plan("DELETE FROM a WHERE b = ';'", Kind::Postgres).as_deref(),
            Some("EXPLAIN DELETE FROM a WHERE b = ';'")
        );
        assert_eq!(plan("SELECT 1 /*! ; DROP TABLE a */", Kind::Mysql), None);
        assert_eq!(plan("ANALYZE DELETE FROM a", Kind::Postgres), None);
    }
}
