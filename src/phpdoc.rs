//! `PHPDoc` blocks: what Enter writes at `/**` and inside one, and where completion keeps
//! quiet. Everything is read from the text alone, so it works without a language server.

mod declaration;
pub(crate) mod lexer;

use crate::text_edit::LineBreak;
use declaration::{Body, Declaration, Function, Param};
use lexer::{End, Start, lex};
use std::path::Path;

/// Declared types that say too little by themselves, so a tag spells them out.
const IMPRECISE: [&str; 6] = [
    "mixed", "array", "iterable", "object", "callable", "closure",
];

pub(crate) fn is_php(path: &Path) -> bool {
    crate::language::server(path).is_some_and(|(language, _)| language == "php")
}

/// Where Enter at byte `at` of `text` writes a whole block: at the end of a line that holds
/// only `/**`, unless the block is already there.
fn opens_block(text: &str, at: usize) -> Option<&str> {
    let (before, after) = text.split_at(at);
    let line = &before[before.rfind('\n').map_or(0, |newline| newline + 1)..];
    let (rest, below) = after.split_once('\n').unwrap_or((after, ""));
    if line.trim() != "/**" || !rest.trim().is_empty() || below.trim_start().starts_with('*') {
        return None;
    }
    let code = &before[..before.rfind("/**")?];
    (lex(code, Start::Html).1 == End::Code).then_some(below)
}

/// The whole block Enter writes at a `/**` at character `at` of the PHP `text`, with the
/// caret on its empty summary line. The block lines up with the code below it, moving the
/// `/**` there if need be.
pub(crate) fn block(text: &str, at: usize) -> Option<LineBreak> {
    let at = crate::byte_at(text, at);
    let below = opens_block(text, at)?;
    let line = &text[text[..at].rfind('\n').map_or(0, |newline| newline + 1)..at];
    let indent = code_indentation(below).unwrap_or_else(|| indentation(line));
    let mut block = new_block(indent, declaration::read(below));
    if indent != indentation(line) {
        let opener = format!("{indent}/**");
        block.caret += opener.chars().count();
        block.text.insert_str(0, &opener);
        block.replaced = line.chars().count();
    }
    Some(block)
}

/// The indentation of the first line of code in `below`; a closing bracket or tag says
/// nothing about what comes before it.
fn code_indentation(below: &str) -> Option<&str> {
    let line = below.lines().find(|line| !line.trim().is_empty())?;
    let code = line.trim_start();
    (!code.starts_with(['}', ')', ']']) && !code.starts_with("?>")).then(|| indentation(line))
}

/// The line Enter starts at character `at` inside an open doc comment.
pub(crate) fn continuation(text: &str, at: usize) -> Option<LineBreak> {
    let (before, after) = text.split_at(crate::byte_at(text, at));
    let End::Doc(opener) = lex(before, Start::Html).1 else {
        return None;
    };
    // Before the `*` of a line a plain new line keeps the block as it is.
    let typed = &before[before.rfind('\n').map_or(0, |newline| newline + 1)..];
    if typed.trim().is_empty() && after.trim_start_matches([' ', '\t']).starts_with('*') {
        return None;
    }
    let line = &text[text[..opener].rfind('\n').map_or(0, |newline| newline + 1)..];
    let text = format!("\n{} * ", indentation(line));
    let caret = text.chars().count();
    Some(LineBreak {
        text,
        caret,
        replaced: 0,
    })
}

/// Whether Enter at character `at` writes a whole block.
pub(crate) fn writes_block(text: &str, at: usize) -> bool {
    opens_block(text, crate::byte_at(text, at)).is_some()
}

/// Whether completion should stay closed at character `at`: in a doc comment, unless a tag is
/// being typed.
pub(crate) fn silences_completion(text: &str, at: usize) -> bool {
    let before = &text[..crate::byte_at(text, at)];
    let word = before.trim_end_matches(is_tag_char);
    !word.ends_with('@') && matches!(lex(before, Start::Html).1, End::Doc(_))
}

/// Whether `c` can be part of a tag name such as `@phpstan-type` or `@ORM\Column`.
pub(crate) fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '\\')
}

fn indentation(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The block that follows a `/**`, with the caret on its empty summary line.
fn new_block(indent: &str, declaration: Option<Declaration>) -> LineBreak {
    let mut text = format!("\n{indent} * ");
    let caret = text.chars().count();
    let tags = declaration.map_or_else(Vec::new, tags);
    if !tags.is_empty() {
        text.push_str(&format!("\n{indent} *"));
    }
    for tag in tags {
        text.push_str(&format!("\n{indent} * {tag}"));
    }
    text.push_str(&format!("\n{indent} */"));
    LineBreak {
        text,
        caret,
        replaced: 0,
    }
}

fn tags(declaration: Declaration) -> Vec<String> {
    match declaration {
        Declaration::Function(function) => function_tags(&function),
        Declaration::Property { declared, value } => {
            let tagged = declared.as_deref().is_none_or(needs_tag);
            let kind = declared.or(value).unwrap_or_else(|| "mixed".into());
            tagged.then(|| format!("@var {kind}")).into_iter().collect()
        }
        Declaration::Local { name, value } => {
            let kind = value.unwrap_or_else(|| "mixed".into());
            needs_tag(&kind)
                .then(|| format!("@var {kind} {name}"))
                .into_iter()
                .collect()
        }
    }
}

fn function_tags(function: &Function) -> Vec<String> {
    let mut tags: Vec<String> = function.params.iter().filter_map(param_tag).collect();
    tags.extend(return_tag(function));
    let thrown = function.body.iter().flat_map(|body| &body.throws);
    tags.extend(thrown.map(|class| format!("@throws {class}")));
    tags
}

fn param_tag(param: &Param) -> Option<String> {
    let kind = match &param.declared {
        None => "mixed".to_owned(),
        Some(declared) if !needs_tag(declared) => return None,
        Some(declared) if param.null_default => nullable(declared),
        Some(declared) => declared.clone(),
    };
    let dots = if param.variadic { "..." } else { "" };
    Some(format!("@param {kind} {dots}{}", param.name))
}

fn return_tag(function: &Function) -> Option<String> {
    let kind = match &function.returns {
        Some(declared) => needs_tag(declared).then_some(declared.as_str())?,
        None if ["__construct", "__destruct"]
            .iter()
            .any(|name| function.name.eq_ignore_ascii_case(name)) =>
        {
            return None;
        }
        None => match &function.body {
            Some(Body {
                returns_value: false,
                ..
            }) => "void",
            _ => "mixed",
        },
    };
    Some(format!("@return {kind}"))
}

/// The names a type is made of.
fn members(declared: &str) -> impl Iterator<Item = &str> {
    declared
        .split(['|', '&', '(', ')', '?'])
        .filter(|member| !member.is_empty())
        .map(|member| member.trim_start_matches('\\'))
}

fn needs_tag(declared: &str) -> bool {
    members(declared).any(|member| {
        IMPRECISE
            .iter()
            .any(|imprecise| member.eq_ignore_ascii_case(imprecise))
    })
}

/// A type whose default is `null` also takes `null`.
fn nullable(declared: &str) -> String {
    let takes_null = declared.starts_with('?')
        || members(declared).any(|member| {
            member.eq_ignore_ascii_case("null") || member.eq_ignore_ascii_case("mixed")
        });
    if takes_null {
        declared.to_owned()
    } else if declared.contains('|') {
        format!("{declared}|null")
    } else if declared.contains('&') {
        format!("({declared})|null")
    } else {
        format!("?{declared}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enter at `|` in the text, which is applied and marked with `|` again.
    fn enter(marked: &str) -> Option<String> {
        let (before, after) = marked.split_once('|').expect("a caret");
        let text = format!("{before}{after}");
        let at = before.chars().count();
        let line_break = block(&text, at).or_else(|| continuation(&text, at))?;
        let (start, end) = line_break
            .text
            .split_at(crate::byte_at(&line_break.text, line_break.caret));
        let kept = before.chars().count() - line_break.replaced;
        let before = &before[..crate::byte_at(before, kept)];
        Some(format!("{before}{start}|{end}{after}"))
    }

    /// The tags of the block written above `below`.
    fn tags_above(below: &str) -> Vec<String> {
        let written = enter(&format!("<?php\n/**|\n{below}")).expect("a block");
        written
            .lines()
            .filter_map(|line| line.strip_prefix(" * @"))
            .map(|tag| format!("@{tag}"))
            .collect()
    }

    #[test]
    fn a_function_gets_tags_where_the_signature_says_too_little() {
        let written = enter(
            "<?php\nclass A\n{\n    /**|\n    public function load($id, ?int $count = null, string ...$tags)\n    {\n        if (!$id) {\n            throw new NotFound();\n        }\n        return [];\n    }\n}\n",
        );
        assert_eq!(
            written.as_deref(),
            Some(
                "<?php\nclass A\n{\n    /**\n     * |\n     *\n     * @param mixed $id\n     * @return mixed\n     * @throws NotFound\n     */\n    public function load($id, ?int $count = null, string ...$tags)\n    {\n        if (!$id) {\n            throw new NotFound();\n        }\n        return [];\n    }\n}\n"
            )
        );
    }

    #[test]
    fn the_example_of_the_user_guide() {
        let below = "public function load($id, int $limit = 10)\n{\n    return $this->find($id, $limit) ?? throw new NotFound();\n}";
        let guide = include_str!("../docs/user-guide.md").replace("\r\n", "\n");
        let written = enter(&format!("<?php\n/**|\n{below}")).expect("a block");
        let written = written.trim_start_matches("<?php\n").replacen('|', "", 1);
        assert!(
            guide.contains(&format!("```php\n{written}\n```")),
            "{written}"
        );
    }

    #[test]
    fn the_block_lines_up_with_the_code_below() {
        for (typed, indent, below) in [
            ("/**", "    ", "    public function f(): void {}"),
            ("        /**", "    ", "    public function f(): void {}"),
            ("    /** ", "", "class A {}"),
            ("/**", "\t\t", "\n\t\tprivate int $a;"),
            (
                "\t/**",
                "    ",
                "    #[Deprecated]\n    public function f(): void {}",
            ),
        ] {
            assert_eq!(
                enter(&format!("<?php\n{typed}|\n{below}")),
                Some(format!(
                    "<?php\n{indent}/**\n{indent} * |\n{indent} */\n{below}"
                )),
                "{typed:?} above {below:?}"
            );
        }
    }

    #[test]
    fn without_code_to_follow_the_block_keeps_its_own_indentation() {
        for below in ["}", "\n}\n", "]);", ");", "?>", "", "\n\n"] {
            assert_eq!(
                enter(&format!("<?php\n    /**|\n{below}")),
                Some(format!("<?php\n    /**\n     * |\n     */\n{below}")),
                "{below:?}"
            );
        }
    }

    #[test]
    fn nothing_to_add_leaves_the_summary_line() {
        for below in [
            "function f(int $a): void {}",
            "class A {}",
            "interface A {}",
            "trait A {}",
            "enum A {}",
            "function f(",
            "echo 1;",
            "",
        ] {
            assert_eq!(
                enter(&format!("<?php\n\t/**|\n\t{below}")),
                Some(format!("<?php\n\t/**\n\t * |\n\t */\n\t{below}")),
                "{below:?}"
            );
        }
    }

    #[test]
    fn precise_parameter_types_get_no_tag() {
        assert_eq!(
            tags_above("function f(int $a, ?User $b, int|string $c, self $d): void {}"),
            [""; 0]
        );
    }

    #[test]
    fn imprecise_parameter_types_are_repeated() {
        assert_eq!(
            tags_above(
                "function f(array &$rows, ?iterable $items, array|string $key, callable ...$filters): void {}"
            ),
            [
                "@param array $rows",
                "@param ?iterable $items",
                "@param array|string $key",
                "@param callable ...$filters",
            ]
        );
        assert_eq!(
            tags_above(
                "function f(array $options = null, \\Closure $c = null, mixed $m = null, $u = null, array|int $i = null): void {}"
            ),
            [
                "@param ?array $options",
                "@param ?\\Closure $c",
                "@param mixed $m",
                "@param mixed $u",
                "@param array|int|null $i",
            ]
        );
    }

    #[test]
    fn promoted_parameters_and_attributes() {
        assert_eq!(
            tags_above(
                "public function __construct(\n    private readonly string $root,\n    #[SensitiveParameter] array $secrets,\n) {}"
            ),
            ["@param array $secrets"]
        );
    }

    #[test]
    fn return_tags_follow_the_declaration_and_the_body() {
        assert_eq!(tags_above("function f(): void {}"), [""; 0]);
        assert_eq!(tags_above("function f(): array {}"), ["@return array"]);
        assert_eq!(tags_above("function f() {}"), ["@return void"]);
        assert_eq!(
            tags_above(
                "function f() { $a = function () { return 1; }; $b = new class { function g() { return 2; } }; }"
            ),
            ["@return void"]
        );
        assert_eq!(tags_above("function f() { yield 1; }"), ["@return mixed"]);
        assert_eq!(
            tags_above("abstract public function f();"),
            ["@return mixed"]
        );
        assert_eq!(tags_above("public function __destruct() {}"), [""; 0]);
    }

    #[test]
    fn thrown_classes() {
        assert_eq!(
            tags_above(
                "function f(): void {\n throw new NotFound(); throw new NotFound(); throw $e;\n $g = function () { throw new Hidden(); };\n}"
            ),
            ["@throws NotFound"]
        );
    }

    #[test]
    fn variables_and_properties() {
        for (below, tags) in [
            ("private $items = [];", vec!["@var array"]),
            ("private string $root;", vec![]),
            ("protected ?array $map = null;", vec!["@var ?array"]),
            ("public $anything;", vec!["@var mixed"]),
            ("private $name = 'x';", vec!["@var string"]),
            ("$rows = load();", vec!["@var mixed $rows"]),
            ("$items = [];", vec!["@var array $items"]),
            ("$user = new User();", vec![]),
            ("$count = 0;", vec![]),
        ] {
            assert_eq!(tags_above(below), tags, "{below}");
        }
    }

    #[test]
    fn only_a_lone_opener_in_code_writes_a_block() {
        for marked in [
            "<?php\n$x = 1; /**|\n",
            "<?php\n/**| text\n",
            "<?php\n$a = '\n/**|\n';\n",
            "<?php\n/*\n/**|\n",
            "/**|\nfunction f() {}",
        ] {
            let (before, after) = marked.split_once('|').expect("a caret");
            assert!(
                !writes_block(&format!("{before}{after}"), before.chars().count()),
                "{marked:?}"
            );
        }
        let text = "<?php\n/**\nfunction f() {}";
        assert!(writes_block(text, 9));
        assert_eq!(
            continuation(text, 9).map(|written| written.text),
            Some("\n * ".into())
        );
    }

    #[test]
    fn enter_continues_an_open_block() {
        assert_eq!(
            enter("<?php\n    /**\n     * Finds users.|\n     */\n").as_deref(),
            Some("<?php\n    /**\n     * Finds users.\n     * |\n     */\n")
        );
        assert_eq!(
            enter("<?php\n\t/** Finds|\n").as_deref(),
            Some("<?php\n\t/** Finds\n\t * |\n")
        );
        // An opener above a block that is there already continues it.
        assert_eq!(
            enter("<?php\n/**|\n * x\n */\n").as_deref(),
            Some("<?php\n/**\n * |\n * x\n */\n")
        );
    }

    #[test]
    fn enter_outside_a_doc_block_is_left_alone() {
        for marked in [
            "<?php\n/** a */|\n",
            "<?php\n/**\n * a\n */|\n",
            "<?php\n/* a|\n */",
            "<?php\n// a|\n",
            "<?php\n/**/|\n",
            "<?php\n$a = '/**|';\n",
            // Before the `*` of a line, where another one would double it.
            "<?php\n/**\n * a\n| * b\n */",
            "<?php\n    /**\n    |* b\n     */",
            "<?php\n/**\n| */",
        ] {
            assert_eq!(enter(marked), None, "{marked:?}");
        }
    }

    #[test]
    fn completion_keeps_quiet_in_doc_comments_except_for_tags() {
        let silent = |marked: &str| {
            let (before, after) = marked.split_once('|').expect("a caret");
            silences_completion(&format!("{before}{after}"), before.chars().count())
        };
        assert!(silent("<?php\n/**|"));
        assert!(silent("<?php\n/**\n * Finds us|\n */"));
        assert!(!silent("<?php\n/**\n * @|\n */"));
        assert!(!silent("<?php\n/**\n * @phpstan-ty|\n */"));
        assert!(!silent("<?php\n/**\n * @ORM\\Col|\n */"));
        assert!(!silent("<?php\n/** a */ us|"));
        assert!(!silent("<?php\n// us|"));
    }
}
