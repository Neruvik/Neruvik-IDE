//! The few PHP tokens a doc block is written from, and where a piece of source ends: in code,
//! in a comment or in a string.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A name or a keyword, with its namespace.
    Word,
    Variable,
    Number,
    /// A quoted string or a heredoc.
    Text,
    Comment,
    DocComment,
    Symbol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Token<'a> {
    pub(super) kind: Kind,
    pub(super) text: &'a str,
}

impl Token<'_> {
    /// Whether this is the symbol `symbol`.
    pub(super) fn is(&self, symbol: &str) -> bool {
        self.kind == Kind::Symbol && self.text == symbol
    }

    /// Whether this is the keyword `word`; PHP keywords ignore case.
    pub(super) fn is_word(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }
}

/// What the source starts in: a whole file starts in HTML, a later part of one in PHP code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Start {
    Html,
    Code,
}

/// What the source ends in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Code,
    Html,
    /// An open doc comment, which starts at this byte.
    Doc(usize),
    /// An open comment of another kind.
    Comment,
    /// An open string or heredoc.
    Text,
}

/// Symbols longer than one character, the longest first.
const SYMBOLS: [&str; 24] = [
    "...", "?->", "===", "!==", "??=", "<=>", "->", "::", "=>", "==", "!=", "<=", ">=", "??", "&&",
    "||", ".=", "+=", "-=", "*=", "/=", "++", "--", "#[",
];

pub(super) fn lex(source: &str, start: Start) -> (Vec<Token<'_>>, End) {
    let mut tokens = Vec::new();
    let mut in_code = start == Start::Code;
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        if !in_code {
            let Some(open) = rest.find("<?") else {
                break;
            };
            let tag = &rest[open..];
            let length = ["<?php", "<?=", "<?"]
                .iter()
                .find(|tag_start| tag.starts_with(**tag_start))
                .map_or(2, |tag_start| tag_start.len());
            at += open + length;
            in_code = true;
            continue;
        }
        let Some(first) = rest.chars().next() else {
            break;
        };
        if first.is_whitespace() {
            at += first.len_utf8();
            continue;
        }
        let (kind, length) = match token(rest, first) {
            Ok(token) => token,
            Err(End::Doc(_)) => return (tokens, End::Doc(at)),
            Err(end) => return (tokens, end),
        };
        let text = &rest[..length];
        tokens.push(Token { kind, text });
        in_code = !(kind == Kind::Symbol && text == "?>");
        at += length;
    }
    let end = if in_code { End::Code } else { End::Html };
    (tokens, end)
}

/// The kind and byte length of the token at the start of `rest`, or what is left open.
fn token(rest: &str, first: char) -> Result<(Kind, usize), End> {
    if rest.starts_with("?>") {
        return Ok((Kind::Symbol, 2));
    }
    if rest.starts_with("//") || (first == '#' && !rest.starts_with("#[")) {
        return line_comment(rest);
    }
    if rest.starts_with("/**") && !rest.starts_with("/**/") {
        return match rest[3..].find("*/") {
            Some(close) => Ok((Kind::DocComment, close + 5)),
            None => Err(End::Doc(0)),
        };
    }
    if let Some(body) = rest.strip_prefix("/*") {
        return match body.find("*/") {
            Some(close) => Ok((Kind::Comment, close + 4)),
            None => Err(End::Comment),
        };
    }
    if matches!(first, '\'' | '"' | '`') {
        return quoted(rest, first);
    }
    if rest.starts_with("<<<") {
        return heredoc(rest);
    }
    if first == '$' && rest[1..].starts_with(is_name_start) {
        return Ok((Kind::Variable, 1 + name_length(&rest[1..])));
    }
    if first.is_ascii_digit() {
        let length = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
            .unwrap_or(rest.len());
        return Ok((Kind::Number, length));
    }
    if is_name_start(first) {
        return Ok((Kind::Word, name_length(rest)));
    }
    let length = SYMBOLS
        .iter()
        .find(|symbol| rest.starts_with(**symbol))
        .map_or_else(|| first.len_utf8(), |symbol| symbol.len());
    Ok((Kind::Symbol, length))
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '\\' || !c.is_ascii()
}

fn name_length(text: &str) -> usize {
    text.find(|c: char| !(is_name_start(c) || c.is_ascii_digit()))
        .unwrap_or(text.len())
}

/// A `//` or `#` comment ends with its line or with the closing tag.
fn line_comment(rest: &str) -> Result<(Kind, usize), End> {
    let newline = rest.find('\n');
    // Only this line is searched: the rest of the file would be read once for every comment.
    let closing = rest[..newline.unwrap_or(rest.len())].find("?>");
    newline
        .into_iter()
        .chain(closing)
        .min()
        .map(|length| (Kind::Comment, length))
        .ok_or(End::Comment)
}

/// What is open inside a string.
enum Open {
    /// A string, by its quote.
    Text(char),
    /// The code of an interpolation such as `{$a["b"]}`, by its open braces.
    Code(usize),
}

/// A string ends at its quote, but not at one inside an interpolation, where strings nest.
fn quoted(rest: &str, quote: char) -> Result<(Kind, usize), End> {
    // Kept here rather than on the call stack: nothing limits how deep they nest.
    let mut open = vec![Open::Text(quote)];
    let mut chars = rest.char_indices().skip(1).peekable();
    while let Some((index, c)) = chars.next() {
        match open.last_mut() {
            Some(Open::Text(quote)) if c == *quote => {
                open.pop();
                if open.is_empty() {
                    return Ok((Kind::Text, index + 1));
                }
            }
            Some(Open::Text(_)) if c == '\\' => {
                chars.next();
            }
            Some(Open::Text(quote)) => {
                let next = chars.peek().map(|&(_, next)| next);
                if *quote != '\'' && matches!((c, next), ('{', Some('$')) | ('$', Some('{'))) {
                    // The brace of `${` is counted here, so it is read past.
                    if c == '$' {
                        chars.next();
                    }
                    open.push(Open::Code(1));
                }
            }
            Some(Open::Code(braces)) => match c {
                '\'' | '"' | '`' => open.push(Open::Text(c)),
                '{' => *braces += 1,
                '}' => {
                    *braces -= 1;
                    if *braces == 0 {
                        open.pop();
                    }
                }
                _ => {}
            },
            None => break,
        }
    }
    Err(End::Text)
}

/// Heredoc and nowdoc end at a line that starts with their label.
fn heredoc(rest: &str) -> Result<(Kind, usize), End> {
    let opener = rest[3..].trim_start_matches([' ', '\t']);
    let opener = opener.strip_prefix(['"', '\'']).unwrap_or(opener);
    let label = &opener[..name_length(opener)];
    if label.is_empty() {
        return Ok((Kind::Symbol, 3));
    }
    let mut at = rest.find('\n').ok_or(End::Text)? + 1;
    for line in rest[at..].split_inclusive('\n') {
        let trimmed = line.trim_start();
        if let Some(after) = trimmed.strip_prefix(label)
            && !after.starts_with(|c: char| is_name_start(c) || c.is_ascii_digit())
        {
            return Ok((Kind::Text, at + line.len() - trimmed.len() + label.len()));
        }
        at += line.len();
    }
    Err(End::Text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(source: &str) -> End {
        lex(source, Start::Code).1
    }

    #[test]
    fn open_comments_and_strings_are_told_apart() {
        assert_eq!(end("$a = 1; /**"), End::Doc(8));
        assert_eq!(end("/** done */ $a"), End::Code);
        assert_eq!(end("/**/"), End::Code);
        assert_eq!(end("/* open"), End::Comment);
        assert_eq!(end("// open /**"), End::Comment);
        assert_eq!(end("# open"), End::Comment);
        assert_eq!(end("// closed\n$a"), End::Code);
        assert_eq!(end("$a = '/**"), End::Text);
        assert_eq!(end("$a = \"\\\" /**"), End::Text);
        assert_eq!(end("$a = <<<EOT\n/**\n"), End::Text);
        assert_eq!(end("$a = <<<'EOT'\n/**\n  EOT;\n"), End::Code);
    }

    #[test]
    fn code_starts_at_the_open_tag() {
        assert_eq!(lex("/** html", Start::Html).1, End::Html);
        assert_eq!(lex("<?php\n/** doc", Start::Html).1, End::Doc(6));
        assert_eq!(lex("<?php $a; ?>\n/** html", Start::Html).1, End::Html);
        assert_eq!(lex("<p>\n<?= $a // x ?>\n</p>", Start::Html).1, End::Html);
    }

    #[test]
    fn names_variables_and_long_symbols_are_single_tokens() {
        let tokens = lex(
            "?\\App\\User $u = [...$a, 1.5, 'x'] #[Attr] ==",
            Start::Code,
        )
        .0;
        let texts: Vec<_> = tokens.iter().map(|token| token.text).collect();
        assert_eq!(
            texts,
            [
                "?",
                "\\App\\User",
                "$u",
                "=",
                "[",
                "...",
                "$a",
                ",",
                "1.5",
                ",",
                "'x'",
                "]",
                "#[",
                "Attr",
                "]",
                "=="
            ]
        );
    }
    #[test]
    fn a_line_comment_ends_with_its_line_or_the_closing_tag_before_it() {
        assert_eq!(lex("// a ?>\n/**", Start::Code).1, End::Html);
        assert_eq!(end("// a\n$b; ?>"), End::Html);
        assert_eq!(end("# a\n/**"), End::Doc(4));
    }

    #[test]
    fn many_line_comments_are_read_in_linear_time() {
        // Searching the rest of the source at every comment takes seconds here.
        let source = "// x\n".repeat(100_000);
        let started = std::time::Instant::now();
        assert_eq!(lex(&source, Start::Code).0.len(), 100_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn quotes_inside_interpolation_do_not_end_the_string() {
        for source in [
            r#"$s = "{$obj->format("/**")}";"#,
            r#"$s = "{$a["}"]}";"#,
            r#"$s = "${f("/**")}";"#,
            r#"$s = "{$a->f("{$b["/*"]}")} /*";"#,
            r#"$s = `ls {$dir->path("//")}`;"#,
            r#"$s = "{$f(function () { return "}"; })} /**";"#,
            // Not interpolation.
            r#"$s = "\{$ {\$a} $ {";"#,
            r"$s = '{$';",
        ] {
            assert_eq!(end(source), End::Code, "{source}");
            assert_eq!(lex(source, Start::Code).0.len(), 4, "{source}");
        }
        assert_eq!(end(r#"$s = "{$a["b"]"#), End::Text);
        // Deep nesting does not recurse.
        assert_eq!(end(&r#""{$a["#.repeat(100_000)), End::Text);
    }
}
