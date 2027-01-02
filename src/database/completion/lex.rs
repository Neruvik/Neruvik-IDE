use super::Kind;
use std::ops::Range;

pub(in crate::database) struct Token<'a> {
    pub text: &'a str,
    pub bytes: Range<usize>,
    pub form: Form,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::database) enum Form {
    Word,
    Name(char),
    Punctuation(char),
    Literal,
    Comment,
}

impl Token<'_> {
    pub fn keyword(&self, word: &str) -> bool {
        self.form == Form::Word && self.text.eq_ignore_ascii_case(word)
    }

    pub fn named(&self) -> bool {
        matches!(self.form, Form::Word | Form::Name(_))
    }

    pub fn name(&self, kind: Option<Kind>) -> String {
        if self.form == Form::Word && kind == Some(Kind::Postgres) {
            self.text.to_ascii_lowercase()
        } else {
            self.name_prefix(self.text)
        }
    }

    pub fn name_prefix(&self, prefix: &str) -> String {
        let Form::Name(end) = self.form else {
            return prefix.to_owned();
        };
        let body = &prefix[1..];
        body.strip_suffix(end)
            .filter(|_| prefix == self.text)
            .unwrap_or(body)
            .replace(&format!("{end}{end}"), &end.to_string())
    }
}

pub(in crate::database) fn tokens(
    text: &str,
    kind: Option<Kind>,
) -> impl Iterator<Item = Token<'_>> {
    let mut offset = 0;
    std::iter::from_fn(move || {
        let rest = text[offset..].trim_start();
        let start = text.len() - rest.len();
        let (size, form) = token(rest, kind)?;
        offset = start + size;
        Some(Token {
            text: &text[start..offset],
            bytes: start..offset,
            form,
        })
    })
}

fn token(text: &str, kind: Option<Kind>) -> Option<(usize, Form)> {
    let first = text.chars().next()?;
    let mysql = kind == Some(Kind::Mysql);
    let postgres = kind == Some(Kind::Postgres);
    let result = match first {
        '-' if text.starts_with("--") => (line_end(text), Form::Comment),
        '#' if mysql => (line_end(text), Form::Comment),
        '/' if text.starts_with("/*") => (block_end(text, postgres), Form::Comment),
        '\'' | '"' | '`' => {
            let literal = first == '\'' || (mysql && first == '"');
            let form = if literal {
                Form::Literal
            } else {
                Form::Name(first)
            };
            (quoted_end(text, first, mysql && literal), form)
        }
        '[' if kind == Some(Kind::Sqlite) => (quoted_end(text, ']', false), Form::Name(']')),
        'E' | 'e' if postgres && text.as_bytes().get(1) == Some(&b'\'') => {
            (1 + quoted_end(&text[1..], '\'', true), Form::Literal)
        }
        '$' if postgres && let Some(size) = dollar_end(text) => (size, Form::Literal),
        c if c.is_alphabetic() || c == '_' => {
            let end = text
                .find(|c: char| {
                    c.is_whitespace()
                        || c.is_ascii() && !c.is_alphanumeric() && !matches!(c, '_' | '$')
                })
                .unwrap_or(text.len());
            (end, Form::Word)
        }
        c => (c.len_utf8(), Form::Punctuation(c)),
    };
    Some(result)
}

fn line_end(text: &str) -> usize {
    text.find('\n').unwrap_or(text.len())
}

fn block_end(text: &str, nested: bool) -> usize {
    let mut rest = &text[2..];
    let mut depth = 1;
    while let Some(index) = rest.find(['/', '*']) {
        rest = &rest[index..];
        if rest.starts_with("*/") {
            depth -= 1;
            if depth == 0 {
                return text.len() - rest.len() + 2;
            }
            rest = &rest[2..];
        } else if nested && rest.starts_with("/*") {
            depth += 1;
            rest = &rest[2..];
        } else {
            rest = &rest[1..];
        }
    }
    text.len()
}

fn quoted_end(text: &str, end: char, backslash: bool) -> usize {
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((index, c)) = chars.next() {
        if (backslash && c == '\\') || (c == end && chars.peek().is_some_and(|&(_, c)| c == end)) {
            chars.next();
        } else if c == end {
            return index + 1;
        }
    }
    text.len()
}

fn dollar_end(text: &str) -> Option<usize> {
    let tag_end = text[1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '_')? + 1;
    if text.as_bytes()[tag_end] != b'$' {
        return None;
    }
    let (tag, body) = text.split_at(tag_end + 1);
    Some(body.find(tag).map_or(text.len(), |end| end + 2 * tag.len()))
}
