//! Data flow inside one function, from a lexical pass over its text.
//!
//! Language servers describe calls but not data, so this module finds parameters,
//! locals and fields, where they are written, read and passed on, and the calls a
//! function makes. It works on brace languages (Rust, PHP, TypeScript, Go, Java)
//! and on indentation-based Python.
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Ident(String),
    Punct(String),
}

#[derive(Clone, Debug, PartialEq)]
struct Lexeme {
    token: Token,
    /// Line relative to the start of the analyzed text.
    line: usize,
}

const KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "def",
    "default",
    "defer",
    "delete",
    "do",
    "echo",
    "elif",
    "else",
    "enum",
    "extends",
    "false",
    "finally",
    "fn",
    "for",
    "foreach",
    "from",
    "func",
    "function",
    "go",
    "if",
    "impl",
    "import",
    "in",
    "instanceof",
    "interface",
    "is",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "new",
    "nil",
    "None",
    "not",
    "null",
    "or",
    "and",
    "pass",
    "print",
    "private",
    "protected",
    "pub",
    "public",
    "raise",
    "range",
    "readonly",
    "ref",
    "return",
    "select",
    "static",
    "struct",
    "super",
    "switch",
    "throw",
    "trait",
    "true",
    "True",
    "False",
    "try",
    "type",
    "typeof",
    "use",
    "var",
    "void",
    "where",
    "while",
    "with",
    "yield",
    "unsafe",
    "dyn",
    "crate",
    "Self",
    "self",
    "this",
    "$this",
    "package",
    "chan",
    "map",
    "lambda",
    "global",
    "nonlocal",
    "assert",
    "del",
    "except",
    "isset",
    "unset",
    "empty",
    "array",
    "list",
    "int",
    "string",
    "bool",
    "float",
    "mixed",
    "u8",
    "u32",
    "u64",
    "usize",
    "i32",
    "i64",
    "f32",
    "f64",
    "str",
];

const ASSIGN: &[&str] = &[
    "=", "+=", "-=", "*=", "/=", "%=", ".=", "??=", "||=", "&&=", "|=", "&=", "^=", "<<=", ">>=",
    ":=", "**=",
];

const PUNCT: &[&str] = &[
    "<<=", ">>=", "??=", "**=", "===", "!==", "->", "=>", "::", "==", "!=", "<=", ">=", "+=", "-=",
    "*=", "/=", "%=", ".=", "||", "&&", "|=", "&=", "^=", ":=", "++", "--", "?.", "**",
];

fn lex(text: &str, python: bool) -> Vec<Lexeme> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 0);
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if (c == '/' && next == Some('/')) || (c == '#' && (python || next != Some('['))) {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                line += usize::from(chars[i] == '\n');
                i += 1;
            }
            i += 2;
        } else if c == '"' || c == '`' || (c == '\'' && !is_lifetime(&chars, i)) {
            i += 1;
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' {
                    i += 1;
                }
                if chars.get(i) == Some(&'\n') {
                    line += 1;
                }
                i += 1;
            }
            i += 1;
            out.push(Lexeme {
                token: Token::Punct("\"\"".into()),
                line,
            });
        } else if c.is_alphabetic() || c == '_' || (c == '$' && next.is_some_and(is_ident_start)) {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Lexeme {
                token: Token::Ident(chars[start..i].iter().collect()),
                line,
            });
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '.') {
                i += 1;
            }
            out.push(Lexeme {
                token: Token::Punct("0".into()),
                line,
            });
        } else {
            let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
            let punct = PUNCT
                .iter()
                .find(|p| rest.starts_with(**p))
                .map_or_else(|| c.to_string(), |p| (*p).to_owned());
            i += punct.chars().count();
            out.push(Lexeme {
                token: Token::Punct(punct),
                line,
            });
        }
    }
    out
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_lifetime(chars: &[char], at: usize) -> bool {
    // Rust lifetimes ('a) and labels are a name that no quote closes.
    if !chars.get(at + 1).is_some_and(|c| is_ident_start(*c)) {
        return false;
    }
    let mut end = at + 1;
    while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
        end += 1;
    }
    chars.get(end) != Some(&'\'')
}

#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    Parameter,
    Write,
    Read,
    /// Read as an argument of the named call.
    Passed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    /// Absolute zero-based line in the file.
    pub line: usize,
    pub access: Access,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    Parameter,
    Local,
    Field,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub role: Role,
    pub uses: Vec<Use>,
}

impl Variable {
    pub fn lines(&self, wanted: impl Fn(&Access) -> bool) -> Vec<usize> {
        let mut lines: Vec<usize> = self
            .uses
            .iter()
            .filter(|use_| wanted(&use_.access))
            .map(|use_| use_.line)
            .collect();
        lines.dedup();
        lines
    }

    pub fn written(&self) -> bool {
        self.uses.iter().any(|use_| use_.access == Access::Write)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow {
    pub variables: Vec<Variable>,
    /// Called names with the line of each call.
    pub calls: Vec<(String, usize)>,
    /// Lines with `return`.
    pub returns: Vec<usize>,
}

impl Flow {
    pub fn call_names(&self) -> BTreeSet<&str> {
        self.calls.iter().map(|(name, _)| name.as_str()).collect()
    }

    pub fn written_fields(&self) -> BTreeSet<&str> {
        self.variables
            .iter()
            .filter(|v| v.role == Role::Field && v.written())
            .map(|v| v.name.as_str())
            .collect()
    }

    pub fn read_fields(&self) -> BTreeSet<&str> {
        self.variables
            .iter()
            .filter(|v| v.role == Role::Field && !v.written())
            .map(|v| v.name.as_str())
            .collect()
    }

    pub fn parameters(&self) -> Vec<&str> {
        self.variables
            .iter()
            .filter(|v| v.role == Role::Parameter)
            .map(|v| v.name.as_str())
            .collect()
    }
}

fn ident(lexemes: &[Lexeme], at: usize) -> Option<&str> {
    match &lexemes.get(at)?.token {
        Token::Ident(name) => Some(name),
        Token::Punct(_) => None,
    }
}

fn punct(lexemes: &[Lexeme], at: usize) -> Option<&str> {
    match &lexemes.get(at)?.token {
        Token::Punct(p) => Some(p),
        Token::Ident(_) => None,
    }
}

fn parameters(lexemes: &[Lexeme], open: usize, close: usize) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    let mut segment_start = open + 1;
    let mut depth = 0;
    for at in open + 1..=close {
        match punct(lexemes, at) {
            Some("(" | "[" | "<" | "{") => depth += 1,
            Some(")" | "]" | ">" | "}") if at != close => depth -= 1,
            _ => {}
        }
        let end = at == close || (depth == 0 && punct(lexemes, at) == Some(","));
        if !end {
            continue;
        }
        let segment: Vec<usize> = (segment_start..at).collect();
        segment_start = at + 1;
        let names: Vec<usize> = segment
            .iter()
            .copied()
            .filter(|&i| ident(lexemes, i).is_some_and(|n| !KEYWORDS.contains(&n)))
            .collect();
        let pick = names
            .iter()
            .copied()
            .find(|&i| ident(lexemes, i).is_some_and(|n| n.starts_with('$')))
            .or_else(|| {
                names
                    .iter()
                    .copied()
                    .find(|&i| punct(lexemes, i + 1) == Some(":"))
            })
            .or_else(|| names.first().copied());
        if let Some(i) = pick {
            found.push((
                ident(lexemes, i).unwrap_or_default().to_owned(),
                lexemes[i].line,
            ));
        }
    }
    found
}

/// Analyze the function whose text starts at `first_line` of the file.
pub fn analyze(function: &str, first_line: usize, python: bool) -> Flow {
    let lexemes = lex(function, python);
    let mut flow = Flow::default();
    let add = |flow: &mut Flow, name: &str, role: Role, line: usize, access: Access| {
        let line = first_line + line;
        match flow.variables.iter_mut().find(|v| v.name == name) {
            Some(variable) => variable.uses.push(Use { line, access }),
            None => flow.variables.push(Variable {
                name: name.to_owned(),
                role,
                uses: vec![Use { line, access }],
            }),
        }
    };
    // The parameter list is the first parenthesized group before the body.
    let body_start = lexemes
        .iter()
        .position(|l| matches!(&l.token, Token::Punct(p) if p == "{" || (python && p == ":")))
        .unwrap_or(lexemes.len());
    let mut skip_until = 0;
    if let Some(open) = (0..body_start).find(|&i| punct(&lexemes, i) == Some("(")) {
        let mut depth = 0;
        let close = (open..body_start)
            .find(|&i| {
                match punct(&lexemes, i) {
                    Some("(") => depth += 1,
                    Some(")") => depth -= 1,
                    _ => {}
                }
                depth == 0
            })
            .unwrap_or(body_start.saturating_sub(1));
        for (name, line) in parameters(&lexemes, open, close) {
            add(&mut flow, &name, Role::Parameter, line, Access::Parameter);
        }
        skip_until = close + 1;
    }
    let body_from = body_start.max(skip_until);
    let mut calls: Vec<Option<String>> = Vec::new();
    let mut declaring = false;
    let mut at = body_from;
    while at < lexemes.len() {
        let line = lexemes[at].line;
        match &lexemes[at].token {
            Token::Punct(p) => {
                let destructuring = at
                    .checked_sub(1)
                    .and_then(|i| ident(&lexemes, i))
                    .is_some_and(|word| matches!(word, "let" | "var" | "const" | "mut"));
                match p.as_str() {
                    "(" => calls.push(None),
                    ")" => {
                        calls.pop();
                    }
                    "{" | "[" if destructuring => {}
                    ";" | "{" | "}" => declaring = false,
                    _ => {}
                }
                at += 1;
                continue;
            }
            Token::Ident(name) => {
                if name == "return" {
                    flow.returns.push(first_line + line);
                }
                if matches!(name.as_str(), "let" | "var" | "const" | "mut") {
                    declaring = true;
                    at += 1;
                    continue;
                }
                // A field: this.x, self.x, $this->x.
                let field = matches!(name.as_str(), "this" | "self" | "$this")
                    && matches!(punct(&lexemes, at + 1), Some("." | "->" | "?."))
                    && ident(&lexemes, at + 2).is_some();
                let (shown, role, end) = if field {
                    let member = ident(&lexemes, at + 2).unwrap_or_default();
                    (format!("{name}.{member}"), Role::Field, at + 2)
                } else {
                    (name.clone(), Role::Local, at)
                };
                let after = punct(&lexemes, end + 1);
                let before = at.checked_sub(1).and_then(|i| punct(&lexemes, i));
                let member_access = matches!(before, Some("." | "->" | "::" | "?."));
                if after == Some("(") {
                    if !KEYWORDS.contains(&shown.as_str()) {
                        let callee = if member_access || field {
                            shown.rsplit('.').next().unwrap_or(&shown).to_owned()
                        } else {
                            shown.clone()
                        };
                        flow.calls.push((callee.clone(), first_line + line));
                        calls.push(Some(callee));
                        at = end + 2;
                        continue;
                    }
                    at = end + 1;
                    continue;
                }
                if KEYWORDS.contains(&shown.as_str()) || (member_access && !field) {
                    at = end + 1;
                    continue;
                }
                let write = declaring
                    || after.is_some_and(|p| ASSIGN.contains(&p) || p == "++" || p == "--")
                    || matches!(before, Some("++" | "--"));
                let access = if write {
                    Access::Write
                } else if let Some(Some(callee)) = calls.last() {
                    Access::Passed(callee.clone())
                } else {
                    Access::Read
                };
                let known = flow.variables.iter().any(|v| v.name == shown);
                if known || write || role == Role::Field {
                    add(&mut flow, &shown, role, line, access);
                }
                // A declaration keyword covers one name, except in destructuring.
                if declaring && !matches!(after, Some("," | ")" | "]" | "}" | ":")) {
                    declaring = false;
                }
                at = end + 1;
            }
        }
    }
    flow
}

/// Zero-based inclusive line span of the function that starts at `start` (brace matching,
/// or indentation for Python).
pub fn function_span(text: &str, start: usize, python: bool) -> Option<(usize, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    lines.get(start)?;
    if python {
        let indent = |line: &str| line.len() - line.trim_start().len();
        let base = indent(lines[start]);
        let mut end = start;
        for (index, line) in lines.iter().enumerate().skip(start + 1) {
            if line.trim().is_empty() {
                continue;
            }
            if indent(line) <= base {
                break;
            }
            end = index;
        }
        return Some((start, end));
    }
    let tail = lines[start..].join("\n");
    let lexemes = lex(&tail, false);
    let mut depth = 0;
    let mut opened = false;
    for lexeme in &lexemes {
        match punct(std::slice::from_ref(lexeme), 0) {
            Some("{") => {
                depth += 1;
                opened = true;
            }
            Some("}") => {
                depth -= 1;
                if opened && depth == 0 {
                    return Some((start, start + lexeme.line));
                }
            }
            Some(";") if !opened => return Some((start, start + lexeme.line)),
            _ => {}
        }
    }
    Some((start, lines.len().saturating_sub(1)))
}

/// Line where `name` is declared as a function or method.
pub fn find_function(text: &str, name: &str) -> Option<usize> {
    let pattern = regex::Regex::new(&format!(
        r"(?:\bfn|\bfunction|\bdef|\bfunc(?:\s*\([^)]*\))?)\s+{}\s*[(<]",
        regex::escape(name)
    ))
    .ok()?;
    let at = pattern.find(text)?.start();
    Some(text[..at].matches('\n').count())
}

pub fn is_python(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|ext| ext == "py")
}

/// The function's text and flow, starting from its declaration line.
pub fn flow_at(text: &str, start: usize, python: bool) -> Option<Flow> {
    let (from, to) = function_span(text, start, python)?;
    let body: Vec<&str> = text.lines().skip(from).take(to - from + 1).collect();
    Some(analyze(&body.join("\n"), from, python))
}

/// What changed between two versions of a function.
#[derive(Debug, Default, PartialEq)]
pub struct Comparison {
    pub calls_added: Vec<String>,
    pub calls_removed: Vec<String>,
    pub writes_added: Vec<String>,
    pub writes_removed: Vec<String>,
    pub reads_added: Vec<String>,
    pub reads_removed: Vec<String>,
    pub parameters_before: Vec<String>,
    pub parameters_after: Vec<String>,
    pub returns: (usize, usize),
}

impl Comparison {
    pub fn unchanged(&self) -> bool {
        self.calls_added.is_empty()
            && self.calls_removed.is_empty()
            && self.writes_added.is_empty()
            && self.writes_removed.is_empty()
            && self.reads_added.is_empty()
            && self.reads_removed.is_empty()
            && self.parameters_before == self.parameters_after
            && self.returns.0 == self.returns.1
    }
}

pub fn compare(before: &Flow, after: &Flow) -> Comparison {
    let diff = |a: BTreeSet<&str>, b: BTreeSet<&str>| -> (Vec<String>, Vec<String>) {
        (
            b.difference(&a).map(|s| (*s).to_owned()).collect(),
            a.difference(&b).map(|s| (*s).to_owned()).collect(),
        )
    };
    let (calls_added, calls_removed) = diff(before.call_names(), after.call_names());
    let (writes_added, writes_removed) = diff(before.written_fields(), after.written_fields());
    let (reads_added, reads_removed) = diff(before.read_fields(), after.read_fields());
    Comparison {
        calls_added,
        calls_removed,
        writes_added,
        writes_removed,
        reads_added,
        reads_removed,
        parameters_before: before
            .parameters()
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        parameters_after: after.parameters().iter().map(|s| (*s).to_owned()).collect(),
        returns: (before.returns.len(), after.returns.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variable<'a>(flow: &'a Flow, name: &str) -> &'a Variable {
        flow.variables
            .iter()
            .find(|v| v.name == name)
            .unwrap_or_else(|| panic!("{name} missing in {:?}", flow.variables))
    }

    #[test]
    fn rust_parameters_locals_and_fields() {
        let text = "fn total(&mut self, items: &[Item], rate: f64) -> f64 {\n    let mut sum = 0.0; // sum = ignored\n    for item in items {\n        sum += price(item, rate);\n    }\n    self.last = sum;\n    log(\"sum = {}\", self.name);\n    return sum;\n}\n";
        let flow = analyze(text, 10, false);
        assert_eq!(flow.parameters(), ["items", "rate"]);
        let sum = variable(&flow, "sum");
        assert_eq!(sum.role, Role::Local);
        assert_eq!(sum.lines(|a| *a == Access::Write), [11, 13]);
        assert_eq!(sum.lines(|a| *a == Access::Read), [15, 17]);
        let rate = variable(&flow, "rate");
        assert_eq!(rate.uses[1].access, Access::Passed("price".into()));
        assert_eq!(variable(&flow, "self.last").role, Role::Field);
        assert!(variable(&flow, "self.last").written());
        assert!(!variable(&flow, "self.name").written());
        assert_eq!(flow.call_names(), ["log", "price"].into());
        assert_eq!(flow.returns, [17]);
        assert_eq!(flow.written_fields(), ["self.last"].into());
        assert_eq!(flow.read_fields(), ["self.name"].into());
    }

    #[test]
    fn php_variables_and_this() {
        let text = "public function find(int $id, ?string $index = null): array\n{\n    $query = ['id' => $id];\n    $this->hits++;\n    return $this->client->search($index ?? $this->index, $query);\n}";
        let flow = analyze(text, 0, false);
        assert_eq!(flow.parameters(), ["$id", "$index"]);
        assert!(variable(&flow, "$query").written());
        assert_eq!(
            variable(&flow, "$query").uses[1].access,
            Access::Passed("search".into())
        );
        assert!(variable(&flow, "$this.hits").written());
        assert_eq!(flow.read_fields(), ["$this.client", "$this.index"].into());
        assert_eq!(flow.call_names(), ["search"].into());
    }

    #[test]
    fn python_and_typescript() {
        let text = "def load(path, retries=3):\n    data = read(path)\n    self.cache = data\n    return data\n";
        let flow = analyze(text, 0, true);
        assert_eq!(flow.parameters(), ["path", "retries"]);
        assert_eq!(
            variable(&flow, "path").uses[1].access,
            Access::Passed("read".into())
        );
        assert!(variable(&flow, "self.cache").written());
        let ts = "async function save(user: User, force = false) {\n  const { id } = user;\n  this.saved.push(id);\n  await api.put(`/u/${id}`, user);\n}";
        let flow = analyze(ts, 0, false);
        assert_eq!(flow.parameters(), ["user", "force"]);
        assert!(variable(&flow, "id").written());
        assert_eq!(flow.call_names(), ["push", "put"].into());
    }

    #[test]
    fn spans_and_declarations() {
        let text = "use x;\n\nfn a() {\n    if b { c(\"}\") }\n}\n\nfn d();\n";
        assert_eq!(find_function(text, "a"), Some(2));
        assert_eq!(function_span(text, 2, false), Some((2, 4)));
        assert_eq!(function_span(text, 6, false), Some((6, 6)));
        let python = "class A:\n    def f(self):\n        x = 1\n\n        return x\n    def g(self):\n        pass\n";
        assert_eq!(find_function(python, "f"), Some(1));
        assert_eq!(function_span(python, 1, true), Some((1, 4)));
        let go = "func (s *Server) Handle(w http.ResponseWriter) {\n}\n";
        assert_eq!(find_function(go, "Handle"), Some(0));
        assert_eq!(find_function(text, "zzz"), None);
    }

    #[test]
    fn comparison_lists_new_and_removed_effects() {
        let before = analyze("fn f(a: u8) {\n    self.n = a;\n    g(a);\n}", 0, false);
        let after = analyze(
            "fn f(a: u8, b: u8) {\n    self.m = self.k + b;\n    h(a);\n    return;\n}",
            0,
            false,
        );
        let comparison = compare(&before, &after);
        assert_eq!(comparison.calls_added, ["h"]);
        assert_eq!(comparison.calls_removed, ["g"]);
        assert_eq!(comparison.writes_added, ["self.m"]);
        assert_eq!(comparison.writes_removed, ["self.n"]);
        assert_eq!(comparison.reads_added, ["self.k"]);
        assert_eq!(comparison.parameters_after, ["a", "b"]);
        assert_eq!(comparison.returns, (0, 1));
        assert!(!comparison.unchanged());
        assert!(compare(&before, &before).unchanged());
    }
}
