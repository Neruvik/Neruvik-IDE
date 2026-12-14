//! Reads the declaration a doc block is written above. Anything it is not sure of is no
//! declaration, and the block then has only its summary line.

use super::lexer::{Kind, Start, Token, lex};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Declaration {
    Function(Function),
    Property {
        /// The declared type, as written without spaces.
        declared: Option<String>,
        /// The type evident from the value.
        value: Option<String>,
    },
    /// An assignment to a local variable.
    Local {
        name: String,
        value: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Function {
    pub(super) name: String,
    pub(super) params: Vec<Param>,
    pub(super) returns: Option<String>,
    /// `None` for an abstract or interface method.
    pub(super) body: Option<Body>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Param {
    pub(super) name: String,
    pub(super) declared: Option<String>,
    pub(super) variadic: bool,
    pub(super) null_default: bool,
}

/// What a function body says about its result, leaving out nested functions and classes.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Body {
    pub(super) returns_value: bool,
    pub(super) throws: Vec<String>,
}

const MODIFIERS: [&str; 8] = [
    "public",
    "protected",
    "private",
    "static",
    "abstract",
    "final",
    "readonly",
    "var",
];

/// The declaration at the start of `source`, which is PHP code.
pub(super) fn read(source: &str) -> Option<Declaration> {
    let mut tokens = lex(source, Start::Code).0;
    // A doc comment in the way documents what follows it, not us.
    let first = tokens.iter().find(|token| token.kind != Kind::Comment)?;
    if first.kind == Kind::DocComment {
        return None;
    }
    tokens.retain(|token| !matches!(token.kind, Kind::Comment | Kind::DocComment));
    Reader { tokens, at: 0 }.declaration()
}

struct Reader<'a> {
    tokens: Vec<Token<'a>>,
    at: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.at).copied()
    }

    fn next(&mut self) -> Option<Token<'a>> {
        let token = self.peek()?;
        self.at += 1;
        Some(token)
    }

    fn eat(&mut self, symbol: &str) -> bool {
        let found = self.peek().is_some_and(|token| token.is(symbol));
        self.at += usize::from(found);
        found
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let found = self.peek().is_some_and(|token| token.is_word(word));
        self.at += usize::from(found);
        found
    }

    /// Skips to after the bracket that closes the one just read.
    fn close(&mut self) -> Option<()> {
        let mut depth = 1_usize;
        while depth > 0 {
            let token = self.next()?;
            if token.is("(") || token.is("[") || token.is("{") || token.is("#[") {
                depth += 1;
            } else if token.is(")") || token.is("]") || token.is("}") {
                depth -= 1;
            }
        }
        Some(())
    }

    fn attributes(&mut self) -> Option<()> {
        while self.eat("#[") {
            self.close()?;
        }
        Some(())
    }

    /// Skips modifiers, including `private(set)`, and reports whether there were any.
    fn modifiers(&mut self) -> bool {
        let mut any = false;
        while self
            .peek()
            .is_some_and(|token| MODIFIERS.iter().any(|modifier| token.is_word(modifier)))
        {
            self.at += 1;
            any = true;
            self.set_visibility();
        }
        any
    }

    /// Skips the `(set)` of `private(set)`; any other parenthesis starts a type.
    fn set_visibility(&mut self) {
        let next = self.tokens.get(self.at..self.at + 3);
        if next.is_some_and(|next| next[0].is("(") && next[1].is_word("set") && next[2].is(")")) {
            self.at += 3;
        }
    }

    fn declaration(&mut self) -> Option<Declaration> {
        self.attributes()?;
        let modified = self.modifiers();
        if self.eat_word("function") {
            return self.function().map(Declaration::Function);
        }
        if ["class", "interface", "trait", "enum", "const"]
            .iter()
            .any(|word| self.peek().is_some_and(|token| token.is_word(word)))
        {
            return None;
        }
        if modified {
            return self.property();
        }
        self.local()
    }

    fn property(&mut self) -> Option<Declaration> {
        let declared = self.type_text();
        self.next().filter(|token| token.kind == Kind::Variable)?;
        let value = if self.eat("=") {
            evident_type(self.value()?)
        } else if self
            .peek()
            .is_some_and(|token| token.is(";") || token.is(",") || token.is("{"))
        {
            None
        } else {
            return None;
        };
        Some(Declaration::Property { declared, value })
    }

    fn local(&mut self) -> Option<Declaration> {
        let name = self.next().filter(|token| token.kind == Kind::Variable)?;
        if name.text == "$this" || !self.eat("=") {
            return None;
        }
        let value = evident_type(self.value()?);
        Some(Declaration::Local {
            name: name.text.to_owned(),
            value,
        })
    }

    /// The tokens of a value up to the end of the statement; `None` when it does not end.
    fn value(&mut self) -> Option<&[Token<'a>]> {
        let start = self.at;
        loop {
            let token = self.peek()?;
            if token.is(";") || token.is(",") || token.is("?>") {
                break;
            }
            self.at += 1;
            if token.is("(") || token.is("[") || token.is("{") || token.is("#[") {
                self.close()?;
            }
        }
        Some(&self.tokens[start..self.at])
    }

    /// A type as written, joined without spaces.
    fn type_text(&mut self) -> Option<String> {
        let mut text = String::new();
        let mut parens = 0_usize;
        while let Some(token) = self.peek() {
            let part = match token.text {
                "?" | "|" => true,
                "(" => {
                    parens += 1;
                    true
                }
                ")" if parens > 0 => {
                    parens -= 1;
                    true
                }
                // An intersection, not a parameter taken by reference.
                "&" => self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|next| next.kind != Kind::Variable && !next.is("...")),
                _ => token.kind == Kind::Word,
            };
            if !part {
                break;
            }
            text.push_str(token.text);
            self.at += 1;
        }
        (!text.is_empty()).then_some(text)
    }

    fn function(&mut self) -> Option<Function> {
        self.eat("&");
        let name = self.next().filter(|token| token.kind == Kind::Word)?;
        if !self.eat("(") {
            return None;
        }
        let mut params = Vec::new();
        while !self.eat(")") {
            params.push(self.param()?);
            if !self.eat(",") && !self.peek()?.is(")") {
                return None;
            }
        }
        let returns = if self.eat(":") {
            Some(self.type_text()?)
        } else {
            None
        };
        let body = if self.eat(";") {
            None
        } else if self.eat("{") {
            Some(self.body()?)
        } else {
            return None;
        };
        Some(Function {
            name: name.text.to_owned(),
            params,
            returns,
            body,
        })
    }

    fn param(&mut self) -> Option<Param> {
        self.attributes()?;
        self.modifiers();
        let declared = self.type_text();
        self.eat("&");
        let variadic = self.eat("...");
        let name = self.next().filter(|token| token.kind == Kind::Variable)?;
        let mut null_default = false;
        if self.eat("=") {
            let start = self.at;
            while !self.peek()?.is(",") && !self.peek()?.is(")") && !self.peek()?.is("{") {
                let token = self.next()?;
                if token.is("(") || token.is("[") {
                    self.close()?;
                }
            }
            null_default = matches!(&self.tokens[start..self.at], [only] if only.is_word("null"));
        }
        // The hooks of a promoted property.
        if self.eat("{") {
            self.close()?;
        }
        Some(Param {
            name: name.text.to_owned(),
            declared,
            variadic,
            null_default,
        })
    }

    /// The body after its `{`; `None` when it does not end.
    fn body(&mut self) -> Option<Body> {
        let mut body = Body::default();
        let mut depth = 1_usize;
        while depth > 0 {
            let token = self.next()?;
            if token.is("(") || token.is(",") {
                self.skip_argument_name();
            } else if token.is("{") {
                depth += 1;
            } else if token.is("}") {
                depth -= 1;
            } else if token.is("->") || token.is("?->") || token.is("::") {
                self.skip_member_name();
            } else if token.is_word("function") {
                self.skip_function()?;
            } else if token.is_word("fn") {
                self.skip_arrow_function()?;
            } else if token.is_word("new") {
                self.skip_anonymous_class()?;
            } else if token.is_word("yield") {
                body.returns_value = true;
            } else if token.is_word("return") {
                let next = self.peek()?;
                body.returns_value |= !next.is(";") && !next.is("?>");
            } else if token.is_word("throw") {
                self.thrown(&mut body.throws);
            }
        }
        Some(body)
    }

    /// Skips the `name` of a named argument, `name: value`, which may be a keyword.
    fn skip_argument_name(&mut self) {
        let next = self.tokens.get(self.at..self.at + 2);
        if next.is_some_and(|next| next[0].kind == Kind::Word && next[1].is(":")) {
            self.at += 2;
        }
    }

    /// Notes the class of a `throw new`, without reading past it.
    fn thrown(&self, throws: &mut Vec<String>) {
        let Some(&[new, class]) = self.tokens.get(self.at..self.at + 2) else {
            return;
        };
        let dynamic = ["class", "static", "readonly"]
            .iter()
            .any(|word| class.is_word(word));
        if new.is_word("new")
            && class.kind == Kind::Word
            && !dynamic
            && !throws.iter().any(|known| known == class.text)
        {
            throws.push(class.text.to_owned());
        }
    }

    /// Skips a nested function after its keyword: up to its body or `;`, then the body.
    fn skip_function(&mut self) -> Option<()> {
        loop {
            let token = self.next()?;
            if token.is("(") {
                self.close()?;
            } else if token.is("{") {
                return self.close();
            } else if token.is(";") {
                return Some(());
            }
        }
    }

    /// Skips the name after `->` or `::`: a member may be named like a keyword.
    fn skip_member_name(&mut self) {
        self.at += usize::from(self.peek().is_some_and(|next| next.kind == Kind::Word));
    }

    /// Skips `(…): type =>` after `fn`.
    fn skip_arrow_signature(&mut self) -> Option<()> {
        while !self.eat("=>") {
            if self.next()?.is("(") {
                self.close()?;
            }
        }
        Some(())
    }

    /// Skips `fn (…) => expression`, leaving what ends the expression.
    fn skip_arrow_function(&mut self) -> Option<()> {
        self.skip_arrow_signature()?;
        // The `?`s of ternaries in the expression whose `:` is still to come.
        let mut ternaries = 0_usize;
        loop {
            let token = self.peek()?;
            if [";", ",", ")", "]", "}"].iter().any(|end| token.is(end))
                || (token.is(":") && ternaries == 0)
            {
                return Some(());
            }
            self.at += 1;
            if token.is("(") || token.is("[") || token.is("{") || token.is("#[") {
                self.close()?;
            } else if token.is("?") {
                ternaries += 1;
            } else if token.is(":") {
                ternaries -= 1;
            } else if token.is("->") || token.is("?->") || token.is("::") {
                self.skip_member_name();
            } else if token.is_word("fn") {
                // The `:` and `?` of a return type belong to no ternary.
                self.skip_arrow_signature()?;
            } else if token.is_word("function") {
                self.skip_function()?;
            }
        }
    }

    /// Skips the body of `new class … {…}` after `new`; other `new`s are left alone.
    fn skip_anonymous_class(&mut self) -> Option<()> {
        self.attributes()?;
        self.eat_word("readonly");
        if !self.eat_word("class") {
            return Some(());
        }
        self.skip_function()
    }
}

/// The type a value shows by itself: a literal, `new` or a closure.
fn evident_type(value: &[Token<'_>]) -> Option<String> {
    let name = match value {
        [only] if only.kind == Kind::Text => "string",
        [only] if only.kind == Kind::Number => number_type(only.text),
        [sign, number] if (sign.is("-") || sign.is("+")) && number.kind == Kind::Number => {
            number_type(number.text)
        }
        [only] if only.is_word("true") || only.is_word("false") => "bool",
        [open, rest @ ..] if open.is("[") && closes_at_end(rest) => "array",
        [array, open, rest @ ..]
            if array.is_word("array") && open.is("(") && closes_at_end(rest) =>
        {
            "array"
        }
        [new, class] if new.is_word("new") && class.kind == Kind::Word => class.text,
        [new, class, open, rest @ ..]
            if new.is_word("new")
                && class.kind == Kind::Word
                && !class.is_word("class")
                && open.is("(")
                && closes_at_end(rest) =>
        {
            class.text
        }
        [first, ..] if first.is_word("function") || first.is_word("fn") => "Closure",
        [first, second, ..]
            if first.is_word("static") && (second.is_word("function") || second.is_word("fn")) =>
        {
            "Closure"
        }
        _ => return None,
    };
    Some(name.to_owned())
}

fn number_type(text: &str) -> &'static str {
    let lower = text.to_ascii_lowercase();
    let radix = ["0x", "0b"].iter().any(|prefix| lower.starts_with(prefix));
    if !radix && (lower.contains('.') || lower.contains('e')) {
        "float"
    } else {
        "int"
    }
}

/// Whether the bracket opened just before `rest` closes with its last token.
fn closes_at_end(rest: &[Token<'_>]) -> bool {
    let mut depth = 1_usize;
    for (index, token) in rest.iter().enumerate() {
        if token.is("(") || token.is("[") || token.is("{") || token.is("#[") {
            depth += 1;
        } else if token.is(")") || token.is("]") || token.is("}") {
            depth -= 1;
            if depth == 0 {
                return index + 1 == rest.len();
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(source: &str) -> Function {
        match read(source) {
            Some(Declaration::Function(function)) => function,
            other => panic!("not a function: {other:?} in {source:?}"),
        }
    }

    fn params(source: &str) -> Vec<(String, Option<String>, bool, bool)> {
        function(source)
            .params
            .into_iter()
            .map(|param| {
                (
                    param.name,
                    param.declared,
                    param.variadic,
                    param.null_default,
                )
            })
            .collect()
    }

    fn param(
        name: &str,
        declared: Option<&str>,
        variadic: bool,
        null_default: bool,
    ) -> (String, Option<String>, bool, bool) {
        (
            name.to_owned(),
            declared.map(str::to_owned),
            variadic,
            null_default,
        )
    }

    fn body(source: &str) -> Body {
        function(&format!("function f() {{\n{source}\n}}"))
            .body
            .expect("a body")
    }

    #[test]
    fn a_signature_over_several_lines_with_attributes() {
        let source = "#[Route('/a', methods: ['GET'])]\n\
            public function __construct(\n\
                private readonly string $root,\n\
                #[SensitiveParameter] array $secrets = [1, 2],\n\
                public private(set) ?int $count = null,\n\
            ) {}";
        assert_eq!(function(source).name, "__construct");
        assert_eq!(
            params(source),
            [
                param("$root", Some("string"), false, false),
                param("$secrets", Some("array"), false, false),
                param("$count", Some("?int"), false, true),
            ]
        );
    }

    #[test]
    fn references_variadics_unions_and_intersections() {
        let source =
            "function f(array &$a, A & B $b, (A&B) | null $c, int|string &...$d, $e = NULL);";
        assert_eq!(
            params(source),
            [
                param("$a", Some("array"), false, false),
                param("$b", Some("A&B"), false, false),
                param("$c", Some("(A&B)|null"), false, false),
                param("$d", Some("int|string"), true, false),
                param("$e", None, false, true),
            ]
        );
        assert_eq!(function(source).body, None);
    }

    #[test]
    fn a_grouped_type_after_a_modifier_is_not_set_visibility() {
        assert_eq!(
            read("private (A&B)|array $items;"),
            Some(Declaration::Property {
                declared: Some("(A&B)|array".into()),
                value: None,
            })
        );
        assert_eq!(
            params("function f(private (A&B)|array $x, protected(set) int $y);"),
            [
                param("$x", Some("(A&B)|array"), false, false),
                param("$y", Some("int"), false, false),
            ]
        );
    }

    #[test]
    fn return_types_and_method_names() {
        let source = "public static function &list(): ?\\App\\Items { return $this->items; }";
        let list = function(source);
        assert_eq!(list.name, "list");
        assert_eq!(list.returns.as_deref(), Some("?\\App\\Items"));
        assert!(list.body.is_some_and(|body| body.returns_value));
    }

    #[test]
    fn what_is_incomplete_or_something_else_is_no_declaration() {
        for source in [
            "function f($a",
            "function f($a)\n\npublic function g() {}",
            "function f() { if (true) {",
            "function () {}",
            "class A {}",
            "final class A {}",
            "interface A {}",
            "trait A {}",
            "enum A {}",
            "const A = 1;",
            "private $a",
            "$a = [",
            "$a == 1;",
            "$this->a = 1;",
            "$a['x'] = 1;",
            "echo 1;",
            "/** other */ function f() {}",
            "",
        ] {
            assert_eq!(read(source), None, "{source:?}");
        }
    }

    #[test]
    fn comments_before_a_declaration_are_skipped() {
        assert_eq!(
            function("// one\n# two\n/* three */\nfunction f() {}").name,
            "f"
        );
    }

    #[test]
    fn properties_and_assignments_with_their_evident_types() {
        let property = |declared: Option<&str>, value: Option<&str>| {
            Some(Declaration::Property {
                declared: declared.map(str::to_owned),
                value: value.map(str::to_owned),
            })
        };
        assert_eq!(read("private $items = [];"), property(None, Some("array")));
        assert_eq!(
            read("private string $root;"),
            property(Some("string"), None)
        );
        assert_eq!(
            read("static $a = array(1), $b;"),
            property(None, Some("array"))
        );
        for (value, evident) in [
            ("load()", None),
            ("[1][0]", None),
            ("'a' . 'b'", None),
            ("null", None),
            ("'a'", Some("string")),
            ("<<<EOT\nx\nEOT", Some("string")),
            ("-1", Some("int")),
            ("0xE1", Some("int")),
            ("1.5", Some("float")),
            ("false", Some("bool")),
            ("new User()", Some("User")),
            ("new User", Some("User")),
            ("new User()->name()", None),
            ("new class {}", None),
            ("fn($a) => $a", Some("Closure")),
            ("static function () {}", Some("Closure")),
        ] {
            assert_eq!(
                read(&format!("$x = {value};")),
                Some(Declaration::Local {
                    name: "$x".into(),
                    value: evident.map(str::to_owned),
                }),
                "{value}"
            );
        }
    }

    #[test]
    fn returned_values_and_yields_count() {
        assert!(body("return 1;").returns_value);
        assert!(body("if ($a) { yield $a; }").returns_value);
        assert!(!body("return;").returns_value);
        assert!(!body("$a->return(); $b = 'return 1'; // return 2\n/* return 3 */").returns_value);
    }

    #[test]
    fn nested_functions_and_classes_are_left_out() {
        let nested = body(
            "$a = function () use ($b): int { throw new Hidden(); return 1; };\n\
             $c = fn($x) => $x ?: throw new Arrow();\n\
             $d = array_map(static fn($x) => [$x], $list);\n\
             $e = new class(1) extends Base { function g() { yield 1; } };\n\
             function named() { return 2; }",
        );
        assert_eq!(nested, Body::default());
    }

    #[test]
    fn named_arguments_are_not_keywords() {
        for source in [
            "run(fn: $a);",
            "run(return: true);",
            "run($a, yield: 1);",
            "run(new: 2, function: 3, throw: 4);",
            "$a->run(return: true);",
        ] {
            assert_eq!(body(source), Body::default(), "{source}");
        }
        // What follows a named argument is still read.
        let after = body("run(fn: $a); throw new Late(); return 1;");
        assert!(after.returns_value);
        assert_eq!(after.throws, ["Late"]);
    }

    #[test]
    fn thrown_classes_are_listed_once_in_order() {
        let thrown = body(
            "throw new NotFound('a');\n\
             throw $e;\n\
             throw new class extends Exception {};\n\
             throw new static();\n\
             throw new $class();\n\
             $x = <<<EOT\nthrow new InString()\nEOT;\n\
             $y = match ($a) { 1 => throw new \\LogicException(), default => 2 };\n\
             throw new NotFound('b');",
        );
        assert_eq!(thrown.throws, ["NotFound", "\\LogicException"]);
    }
    #[test]
    fn an_arrow_function_ends_at_the_colon_of_the_ternary_around_it() {
        for source in [
            "$g = $flag ? fn() => 1 : throw new Outer();",
            "$g = $a ? fn() => $x ?: $y : throw new Outer();",
            "$g = $a ? fn() => $b ? 1 : 2 : throw new Outer();",
            "$g = $a ? fn() => fn(): ?int => 1 : throw new Outer();",
            "$g = $a ? fn() => static function (): ?int { return 1; } : throw new Outer();",
            "$g = $a ? fn() => $x::fn() : throw new Outer();",
        ] {
            assert_eq!(body(source).throws, ["Outer"], "{source}");
        }
        for source in [
            "$g = fn() => $x ?: throw new Inner();",
            "$g = $a ? fn() => $b ? 1 : throw new Inner() : null;",
            "$g = fn() => fn(): ?int => throw new Inner();",
            "$g = fn() => function (): int { return 1; } ?: throw new Inner();",
            "$g = $x ?? fn() => $y ?? throw new Inner();",
        ] {
            assert_eq!(body(source), Body::default(), "{source}");
        }
    }
}
