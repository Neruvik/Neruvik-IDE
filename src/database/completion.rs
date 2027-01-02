//! Completion uses the statement around the caret, including clauses after it.
mod lex;

use super::{Kind, TableName, quote_identifier};
use crate::{byte_at, completion::Local};
use lex::Token;
pub(super) use lex::{Form, tokens};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

const START: &[&str] = &[
    "ALTER TABLE",
    "BEGIN",
    "COMMIT",
    "CREATE TABLE",
    "CREATE VIEW",
    "DELETE FROM",
    "DROP TABLE",
    "EXPLAIN",
    "INSERT INTO",
    "ROLLBACK",
    "SELECT",
    "UPDATE",
    "WITH",
];
const CLAUSES: &[&str] = &[
    "AS",
    "FROM",
    "GROUP BY",
    "HAVING",
    "JOIN",
    "LEFT JOIN",
    "LIMIT",
    "OFFSET",
    "ON",
    "ORDER BY",
    "SET",
    "UNION",
    "VALUES",
    "WHERE",
];
const EXPRESSIONS: &[&str] = &[
    "AND", "ASC", "BETWEEN", "CASE", "DESC", "DISTINCT", "EXISTS", "IN", "IS NULL", "LIKE", "NOT",
    "OR",
];
const MAX_SUGGESTIONS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fetch {
    Tables,
    Columns(TableName),
}

#[derive(Default)]
pub(super) struct Schema {
    pub tables: Option<Vec<TableName>>,
    pub columns: BTreeMap<TableName, Vec<String>>,
}

pub(super) struct Context {
    kind: Option<Kind>,
    prefix: String,
    replace: Range<usize>,
    position: Position,
    qualifier: Option<String>,
    relations: Vec<Relation>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Start,
    Tables,
    Columns,
    Clause,
}

struct Relation {
    schema: Option<String>,
    name: String,
    alias: Option<String>,
}

impl Context {
    pub fn at(text: &str, cursor: usize, kind: Option<Kind>) -> Option<Self> {
        let caret = byte_at(text, cursor);
        let statement = statement(text, caret, kind);
        if statement.iter().any(|token| {
            matches!(token.form, Form::Literal | Form::Comment)
                && token.bytes.start < caret
                && caret <= token.bytes.end
        }) {
            return None;
        }
        let word = statement
            .iter()
            .find(|token| token.named() && token.bytes.start <= caret && caret <= token.bytes.end);
        let (prefix, replace) = word.map_or_else(
            || (String::new(), cursor..cursor),
            |word| {
                let before = &text[word.bytes.start..caret];
                let after = &text[caret..word.bytes.end];
                (
                    if before.is_empty() {
                        String::new()
                    } else {
                        word.name_prefix(before)
                    },
                    cursor - before.chars().count()..cursor + after.chars().count(),
                )
            },
        );
        let start = word.map_or(caret, |word| word.bytes.start);
        let query = outer_tokens(&statement, start);
        let before = query.partition_point(|token| token.bytes.start < start);
        let (qualifier, prefix_end) = qualifier(&query[..before], kind);
        let (position, relations) = context(&query, prefix_end, kind);
        Some(Self {
            kind,
            prefix,
            replace,
            position,
            qualifier,
            relations,
        })
    }

    pub fn fetch(&self, schema: &Schema) -> Option<Fetch> {
        match self.position {
            Position::Tables if schema.tables.is_none() => Some(Fetch::Tables),
            Position::Columns if !self.relations.is_empty() => {
                if schema.tables.is_none() {
                    return Some(Fetch::Tables);
                }
                self.resolved(schema)
                    .find(|table| !schema.columns.contains_key(*table))
                    .map(|table| Fetch::Columns(table.clone()))
            }
            _ => None,
        }
    }

    pub fn items(&self, schema: &Schema) -> Vec<Local> {
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();
        if let Some(kind) = self.kind {
            match self.position {
                Position::Tables => self.tables(kind, schema, &mut items),
                Position::Columns => {
                    for table in self.resolved(schema) {
                        for column in schema.columns.get(table).into_iter().flatten() {
                            if self.matches(column) && seen.insert(column) {
                                items.push(self.item(
                                    column.clone(),
                                    table.display(),
                                    5,
                                    quote_identifier(column, kind),
                                ));
                            }
                            if items.len() >= MAX_SUGGESTIONS {
                                return items;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if self.qualifier.is_none() {
            items.extend(
                self.keywords()
                    .filter(|word| self.matches(word))
                    .map(|word| self.item(word.to_owned(), String::new(), 14, word.to_owned())),
            );
        }
        items.truncate(MAX_SUGGESTIONS);
        items
    }

    fn tables(&self, kind: Kind, schema: &Schema, items: &mut Vec<Local>) {
        let mut schemas = BTreeSet::new();
        for table in schema.tables.iter().flatten() {
            if let Some(qualifier) = &self.qualifier {
                if table.schema.as_deref() == Some(qualifier) && self.matches(&table.name) {
                    items.push(self.item(
                        table.name.clone(),
                        qualifier.clone(),
                        7,
                        quote_identifier(&table.name, kind),
                    ));
                }
            } else {
                if let Some(schema) = &table.schema
                    && self.matches(schema)
                    && schemas.insert(schema)
                {
                    items.push(self.item(
                        schema.clone(),
                        String::new(),
                        9,
                        quote_identifier(schema, kind),
                    ));
                }
                if self.matches(&table.name) {
                    items.push(self.item(table.display(), String::new(), 7, table.quoted(kind)));
                }
            }
            if items.len() >= MAX_SUGGESTIONS {
                break;
            }
        }
    }

    fn resolved<'a>(&'a self, schema: &'a Schema) -> impl Iterator<Item = &'a TableName> {
        self.relations
            .iter()
            .filter(|relation| {
                self.qualifier.as_ref().is_none_or(|qualifier| {
                    same_name(
                        relation.alias.as_ref().unwrap_or(&relation.name),
                        qualifier,
                        self.kind,
                    )
                })
            })
            .filter_map(|relation| relation.resolve(schema, self.kind))
    }

    fn matches(&self, name: &str) -> bool {
        name.to_lowercase().starts_with(&self.prefix.to_lowercase())
    }

    fn item(&self, label: String, detail: String, kind: u64, insert: String) -> Local {
        Local {
            label,
            detail,
            kind,
            replace: self.replace.clone(),
            insert,
        }
    }

    fn keywords(&self) -> impl Iterator<Item = &'static str> {
        let common = match self.position {
            Position::Start => START,
            Position::Tables => &[],
            Position::Columns | Position::Clause => CLAUSES,
        };
        let specific: &[&str] = match (self.kind, self.position) {
            (Some(Kind::Postgres), Position::Start) => &["DO", "TRUNCATE", "VACUUM"],
            (Some(Kind::Postgres), Position::Columns) => &["ILIKE", "ON CONFLICT", "RETURNING"],
            (Some(Kind::Postgres), Position::Clause) => &["ON CONFLICT", "RETURNING"],
            (Some(Kind::Mysql), Position::Start) => {
                &["DESCRIBE", "REPLACE INTO", "SHOW TABLES", "TRUNCATE"]
            }
            (Some(Kind::Mysql), Position::Columns | Position::Clause) => {
                &["ON DUPLICATE KEY UPDATE"]
            }
            (Some(Kind::Sqlite), Position::Start) => {
                &["INSERT OR REPLACE INTO", "PRAGMA", "VACUUM"]
            }
            (Some(Kind::Sqlite), Position::Columns | Position::Clause) => {
                &["ON CONFLICT", "RETURNING"]
            }
            _ => &[],
        };
        let expressions = if self.position == Position::Columns {
            EXPRESSIONS
        } else {
            &[]
        };
        common.iter().chain(specific).chain(expressions).copied()
    }
}

impl Relation {
    fn resolve<'a>(&self, schema: &'a Schema, kind: Option<Kind>) -> Option<&'a TableName> {
        let mut matches = schema.tables.iter().flatten().filter(|table| {
            same_name(&table.name, &self.name, kind)
                && self
                    .schema
                    .as_ref()
                    .is_none_or(|name| table.schema.as_ref() == Some(name))
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }
}

fn same_name(left: &str, right: &str, kind: Option<Kind>) -> bool {
    if kind == Some(Kind::Sqlite) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn statement(text: &str, caret: usize, kind: Option<Kind>) -> Vec<Token<'_>> {
    let mut statement = Vec::new();
    for token in tokens(text, kind) {
        if token.form == Form::Punctuation(';') {
            if token.bytes.start >= caret {
                break;
            }
            statement.clear();
        } else {
            statement.push(token);
        }
    }
    statement
}

/// Keep the outer clauses of the query containing the caret. Parentheses used by
/// expressions don't start a new query, but a parenthesized SELECT does.
fn outer_tokens<'a>(statement: &'a [Token<'a>], caret: usize) -> Vec<&'a Token<'a>> {
    let mut opens = Vec::new();
    for (index, token) in statement
        .iter()
        .enumerate()
        .take_while(|(_, token)| token.bytes.start < caret)
    {
        match token.form {
            Form::Punctuation('(') => opens.push(index),
            Form::Punctuation(')') => {
                opens.pop();
            }
            _ => {}
        }
    }
    let start = opens.into_iter().rev().find(|&index| {
        statement
            .get(index + 1)
            .is_some_and(|token| token.keyword("SELECT") || token.keyword("WITH"))
    });
    let mut depth = 0;
    let mut query = Vec::new();
    for token in &statement[start.map_or(0, |index| index + 1)..] {
        match token.form {
            Form::Punctuation(')') if depth == 0 => break,
            Form::Punctuation(')') => depth -= 1,
            _ => {}
        }
        if depth == 0 && token.form != Form::Comment {
            query.push(token);
        }
        if token.form == Form::Punctuation('(') {
            depth += 1;
        }
    }
    query
}

fn qualifier(query: &[&Token<'_>], kind: Option<Kind>) -> (Option<String>, usize) {
    if let [.., name, dot] = query
        && name.named()
        && dot.form == Form::Punctuation('.')
    {
        (Some(name.name(kind)), query.len() - 2)
    } else {
        (None, query.len())
    }
}

fn context(query: &[&Token<'_>], before: usize, kind: Option<Kind>) -> (Position, Vec<Relation>) {
    let mut position = Position::Start;
    let mut at_caret = None;
    let mut from = false;
    let mut relations = Vec::new();
    for (index, token) in query.iter().enumerate() {
        if index == before {
            at_caret = Some(position);
        }
        if position == Position::Tables
            && let Some(relation) = relation(&query[index..], kind)
        {
            relations.push(relation);
        }
        position = if table_word(token) || (from && token.form == Form::Punctuation(',')) {
            from = from || token.keyword("FROM") || token.keyword("JOIN");
            Position::Tables
        } else if expression_word(token) {
            from = false;
            Position::Columns
        } else if position == Position::Columns {
            position
        } else {
            Position::Clause
        };
    }
    let position = if insert_columns(&query[..before]) {
        Position::Columns
    } else {
        at_caret.unwrap_or(position)
    };
    (position, relations)
}

fn insert_columns(before: &[&Token<'_>]) -> bool {
    before
        .first()
        .is_some_and(|token| token.keyword("INSERT") || token.keyword("REPLACE"))
        && before
            .last()
            .is_some_and(|token| token.form == Form::Punctuation('('))
        && !before
            .iter()
            .any(|token| token.keyword("VALUES") || token.keyword("SELECT"))
}

fn relation(tokens: &[&Token<'_>], kind: Option<Kind>) -> Option<Relation> {
    let first = identifier(tokens.first()?, kind)?;
    let (schema, name, tail) = if let [_, dot, second, rest @ ..] = tokens
        && dot.form == Form::Punctuation('.')
    {
        (Some(first), identifier(second, kind)?, rest)
    } else {
        (None, first, &tokens[1..])
    };
    let tail = if tail.first().is_some_and(|token| token.keyword("AS")) {
        &tail[1..]
    } else {
        tail
    };
    let alias = tail.first().and_then(|token| identifier(token, kind));
    Some(Relation {
        schema,
        name,
        alias,
    })
}

fn identifier(token: &Token<'_>, kind: Option<Kind>) -> Option<String> {
    (token.named()
        && !table_word(token)
        && !expression_word(token)
        && ![
            "AS", "BY", "FULL", "INNER", "LEFT", "LIMIT", "NATURAL", "OFFSET", "OUTER", "RIGHT",
            "CROSS", "UNION", "USING", "VALUES",
        ]
        .iter()
        .any(|word| token.keyword(word)))
    .then(|| token.name(kind))
}

fn table_word(token: &Token<'_>) -> bool {
    ["FROM", "JOIN", "UPDATE", "INTO", "TABLE"]
        .iter()
        .any(|word| token.keyword(word))
}

fn expression_word(token: &Token<'_>) -> bool {
    [
        "SELECT",
        "WHERE",
        "ON",
        "SET",
        "GROUP",
        "ORDER",
        "HAVING",
        "RETURNING",
    ]
    .iter()
    .any(|word| token.keyword(word))
}

pub(super) fn changes_schema(sql: &str, kind: Kind) -> bool {
    let mut first = true;
    for token in tokens(sql, Some(kind)) {
        match token.form {
            Form::Comment => {}
            Form::Punctuation(';') => first = true,
            _ if first => {
                if [
                    "CREATE", "ALTER", "DROP", "RENAME", "ATTACH", "DETACH", "USE", "COMMIT",
                    "ROLLBACK",
                ]
                .iter()
                .any(|word| token.keyword(word))
                {
                    return true;
                }
                first = false;
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests;
