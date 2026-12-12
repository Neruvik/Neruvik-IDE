//! `.env` files: `KEY=value` lines with `export`, comments, quotes and `${OTHER}`.
//!
//! Nothing here touches the editor, so the module can move into a plugin.

use std::collections::BTreeMap;

/// A line that could not be read, counted from one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

/// The variables of one file, in the order they were written, and what was wrong with it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub entries: Vec<(String, String)>,
    pub problems: Vec<Problem>,
}

fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The value of `${name}` or `${name:-fallback}`: a variable defined earlier (in this
/// file or in `known`), then one of the process, then the fallback.
fn lookup(
    reference: &str,
    earlier: &BTreeMap<String, String>,
    known: &BTreeMap<String, String>,
) -> Option<String> {
    let (name, fallback) = match reference.split_once(":-") {
        Some((name, fallback)) => (name, Some(fallback)),
        None => (reference, None),
    };
    let name = name.trim();
    earlier
        .get(name)
        .or_else(|| known.get(name))
        .cloned()
        .or_else(|| std::env::var(name).ok())
        .or_else(|| fallback.map(str::to_owned))
}

/// Replaces `${…}` in `text`; a lone `$` stays as it is.
fn expand(
    text: &str,
    earlier: &BTreeMap<String, String>,
    known: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find('}')
            .ok_or_else(|| t!("http.env.error.unclosed").into_owned())?;
        let reference = &after[..end];
        let value = lookup(reference, earlier, known)
            .ok_or_else(|| t!("http.env.error.undefined", name = reference.trim()).into_owned())?;
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// What a double-quoted value says for a backslash and the character after it.
fn unescape(character: char) -> char {
    match character {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        other => other,
    }
}

/// Reads a double-quoted value, and returns it with the text after the closing quote.
fn double_quoted(text: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((value, &text[at + 1..])),
            '\\' => value.push(unescape(chars.next()?.1)),
            other => value.push(other),
        }
    }
    None
}

/// The unquoted value, without a trailing ` # comment`.
fn bare(text: &str) -> &str {
    let mut previous_space = false;
    for (at, c) in text.char_indices() {
        if c == '#' && previous_space {
            return text[..at].trim_end();
        }
        previous_space = c.is_whitespace();
    }
    text.trim_end()
}

/// Whether only a comment (or nothing) follows.
fn only_comment(rest: &str) -> bool {
    let rest = rest.trim();
    rest.is_empty() || rest.starts_with('#')
}

fn value_of(
    text: &str,
    earlier: &BTreeMap<String, String>,
    known: &BTreeMap<String, String>,
) -> Result<String, String> {
    if let Some(quoted) = text.strip_prefix('\'') {
        let (value, rest) = quoted
            .split_once('\'')
            .ok_or_else(|| t!("http.env.error.quote").into_owned())?;
        return if only_comment(rest) {
            Ok(value.to_owned())
        } else {
            Err(t!("http.env.error.after_quote").into_owned())
        };
    }
    if let Some(quoted) = text.strip_prefix('"') {
        let (value, rest) =
            double_quoted(quoted).ok_or_else(|| t!("http.env.error.quote").into_owned())?;
        return if only_comment(rest) {
            expand(&value, earlier, known)
        } else {
            Err(t!("http.env.error.after_quote").into_owned())
        };
    }
    expand(bare(text), earlier, known)
}

/// Reads `text`. `known` holds the variables of files read before this one, for `${…}`.
pub fn parse(text: &str, known: &BTreeMap<String, String>) -> Parsed {
    let mut parsed = Parsed::default();
    let mut earlier = BTreeMap::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map_or(line, str::trim_start);
        let result = line
            .split_once('=')
            .ok_or_else(|| t!("http.env.error.no_equals").into_owned())
            .and_then(|(key, value)| {
                let key = key.trim();
                if !valid_key(key) {
                    return Err(t!("http.env.error.name", name = key).into_owned());
                }
                Ok((
                    key.to_owned(),
                    value_of(value.trim_start(), &earlier, known)?,
                ))
            });
        match result {
            Ok((key, value)) => {
                earlier.insert(key.clone(), value.clone());
                parsed.entries.push((key, value));
            }
            Err(message) => parsed.problems.push(Problem {
                line: index + 1,
                message,
            }),
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> BTreeMap<String, String> {
        let parsed = parse(text, &BTreeMap::new());
        assert_eq!(parsed.problems, [], "{text}");
        parsed.entries.into_iter().collect()
    }

    #[test]
    fn plain_export_and_comment_lines_are_read() {
        let values = read(
            "# comment\n\nA=1\nexport B = two words # trailing\nC=\n  D=x#not a comment\nexport=5\n",
        );
        assert_eq!(values["A"], "1");
        assert_eq!(values["B"], "two words");
        assert_eq!(values["C"], "");
        assert_eq!(values["D"], "x#not a comment");
        assert_eq!(values["export"], "5");
    }

    #[test]
    fn quotes_and_escapes_follow_the_usual_rules() {
        let values = read(
            "A=\"line\\none\\t\\\"q\\\" # kept\"  # c\nB='raw \\n ${A} # kept'\nC=\"\"\nD='' # c\n",
        );
        assert_eq!(values["A"], "line\none\t\"q\" # kept");
        assert_eq!(values["B"], "raw \\n ${A} # kept");
        assert_eq!(values["C"], "");
        assert_eq!(values["D"], "");
    }

    #[test]
    fn references_use_earlier_values_then_known_ones() {
        let mut known = BTreeMap::new();
        known.insert("ROOT".to_owned(), "/srv".to_owned());
        let parsed = parse(
            "BASE=${ROOT}/app\nURL=\"http://${HOST:-localhost}${BASE}\"\nPRICE=$5\n",
            &known,
        );
        assert_eq!(parsed.problems, []);
        let values: BTreeMap<_, _> = parsed.entries.into_iter().collect();
        assert_eq!(values["BASE"], "/srv/app");
        assert_eq!(values["URL"], "http://localhost/srv/app");
        assert_eq!(values["PRICE"], "$5");
    }

    #[test]
    fn bad_lines_are_reported_with_their_numbers_and_the_rest_is_kept() {
        let parsed = parse(
            "OK=1\nnot a pair\n1BAD=x\nQ=\"open\nR='a'b\nS=${NERUVIK_SURELY_UNDEFINED}\nT=${open\nOK2=2\n",
            &BTreeMap::new(),
        );
        let lines: Vec<usize> = parsed.problems.iter().map(|p| p.line).collect();
        assert_eq!(lines, [2, 3, 4, 5, 6, 7]);
        let keys: Vec<&str> = parsed.entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["OK", "OK2"]);
    }
}
