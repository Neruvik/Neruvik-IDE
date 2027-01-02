//! The classes of a PHP file with their methods, and which of them `PHPUnit` can run.
//!
//! Only the text of one file is read, so what a class inherits from others is not known: the
//! names of its parent and traits lead there.

use crate::phpdoc::lexer::{Kind, Start, Token, lex};
use std::collections::HashMap;
use std::path::Path;

/// The attribute of `PHPUnit` that marks a test whose name does not start with `test`.
const TEST: &str = "PHPUnit\\Framework\\Attributes\\Test";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Class {
    /// With its namespace.
    pub name: String,
    /// It can be made: neither abstract nor a trait, an interface or an enumeration.
    pub concrete: bool,
    /// Its line, from 0.
    pub line: usize,
    /// The class that it extends, with its namespace.
    pub parent: Option<String>,
    /// The traits that it uses, with their namespaces.
    pub traits: Vec<String>,
    pub methods: Vec<Method>,
}

impl Class {
    /// The name without the namespace.
    pub(crate) fn short(&self) -> &str {
        short(&self.name)
    }
}

/// A class name without its namespace.
pub(crate) fn short(name: &str) -> &str {
    name.rsplit('\\').next().unwrap_or(name)
}

/// The namespace of a class, and its name in it.
pub(super) fn levels(class: &str) -> Vec<&str> {
    let (space, name) = class.rsplit_once('\\').unwrap_or(("", class));
    vec![space, name]
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Method {
    pub name: String,
    /// The line of its name, from 0.
    pub line: usize,
    pub test: Test,
    /// It can be called on an object from outside.
    pub public: bool,
}

/// What makes a method a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Test {
    No,
    /// `test` at the start of its name, or the attribute.
    Yes,
    /// Only `@test` in its doc comment, which `PHPUnit` 12 no longer reads.
    Annotated,
}

/// A test of a file: its line, and the names of its class and method.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub line: usize,
    pub class: String,
    pub method: String,
    pub annotated: bool,
}

/// The test methods that a file declares in classes that `PHPUnit` runs.
///
/// A class of the project can have a method `testConnection` too. So the class has to extend
/// another one, and its name, that of its parent or its directory has to speak of tests. Methods
/// of abstract classes and traits are left out: they run as tests of other classes.
pub(crate) fn tests(path: &Path, source: &str) -> Vec<Found> {
    let place = path.iter().rev().skip(1).any(|part| {
        ["test", "tests"]
            .iter()
            .any(|name| part.eq_ignore_ascii_case(name))
    });
    let speaks = |class: &Class| {
        class.short().ends_with("Test")
            || class.parent.as_deref().is_some_and(|parent| {
                let parent = short(parent);
                parent.ends_with("TestCase") || parent.ends_with("Test")
            })
    };
    classes(source)
        .into_iter()
        .filter(|class| class.concrete && class.parent.is_some() && (place || speaks(class)))
        .flat_map(|class| {
            let tests = class.methods.into_iter();
            tests
                .filter(|method| method.test != Test::No)
                .map(move |method| Found {
                    line: method.line,
                    class: class.name.clone(),
                    method: method.name,
                    annotated: method.test == Test::Annotated,
                })
        })
        .collect()
}

/// The named classes, traits, interfaces and enumerations of a file.
pub(crate) fn classes(source: &str) -> Vec<Class> {
    let (tokens, _) = lex(source, Start::Html);
    let tokens: Vec<Token<'_>> = tokens
        .into_iter()
        .filter(|token| token.kind != Kind::Comment)
        .collect();
    Reader {
        tokens: &tokens,
        at: 0,
        lines: Lines::new(source),
        names: Names::default(),
    }
    .read()
}

/// Counts the lines up to tokens that come one after another.
struct Lines<'a> {
    source: &'a str,
    at: usize,
    line: usize,
}

impl<'a> Lines<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            at: 0,
            line: 0,
        }
    }

    /// The line of a token, which is a piece of the source.
    fn of(&mut self, token: &Token<'_>) -> usize {
        let at = token.text.as_ptr() as usize - self.source.as_ptr() as usize;
        if let Some(between) = self.source.get(self.at..at) {
            self.line += between.matches('\n').count();
            self.at = at;
        }
        self.line
    }
}

/// What names of classes stand for in a file.
#[derive(Default)]
struct Names {
    namespace: String,
    /// The full names of imported classes, by their names here in small letters.
    imported: HashMap<String, String>,
}

impl Names {
    fn import(&mut self, name: &str, alias: Option<&str>) {
        let name = name.trim_start_matches('\\');
        let alias = alias.unwrap_or_else(|| short(name)).to_lowercase();
        self.imported.insert(alias, name.to_owned());
    }

    fn full(&self, name: &str) -> String {
        if let Some(absolute) = name.strip_prefix('\\') {
            return absolute.to_owned();
        }
        let (first, rest) = name
            .split_once('\\')
            .map_or((name, None), |(first, rest)| (first, Some(rest)));
        let first = if first.eq_ignore_ascii_case("namespace") && rest.is_some() {
            Some(self.namespace.clone())
        } else {
            self.imported.get(&first.to_lowercase()).cloned()
        };
        match (first, rest) {
            (Some(first), Some(rest)) if first.is_empty() => rest.to_owned(),
            (Some(first), Some(rest)) => format!("{first}\\{rest}"),
            (Some(first), None) => first,
            (None, _) => self.own(name),
        }
    }

    /// The full name of what this file declares.
    fn own(&self, name: &str) -> String {
        if self.namespace.is_empty() {
            name.to_owned()
        } else {
            format!("{}\\{name}", self.namespace)
        }
    }
}

struct Reader<'t, 's> {
    tokens: &'t [Token<'s>],
    at: usize,
    lines: Lines<'s>,
    names: Names,
}

impl<'t, 's> Reader<'t, 's> {
    fn peek(&self) -> Option<&'t Token<'s>> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<&'t Token<'s>> {
        let token = self.tokens.get(self.at)?;
        self.at += 1;
        Some(token)
    }

    /// The next token when it is a name.
    fn word(&mut self) -> Option<&'s str> {
        let token = self.peek().filter(|token| token.kind == Kind::Word)?;
        self.at += 1;
        Some(token.text)
    }

    fn read(mut self) -> Vec<Class> {
        let mut found = Vec::new();
        let mut abstracted = false;
        while let Some(token) = self.next() {
            if token.is("#[") {
                self.attributes();
            } else if token.is_word("namespace") {
                let name = self.word().unwrap_or_default();
                self.names = Names {
                    namespace: name.to_owned(),
                    ..Names::default()
                };
            } else if token.is_word("use") {
                self.imports();
            } else if token.is_word("function") || token.is_word("fn") {
                self.skip_function();
            } else if token.is_word("abstract") {
                abstracted = true;
                continue;
            } else if token.is_word("final") || token.is_word("readonly") {
                continue;
            } else if ["class", "trait", "interface", "enum"]
                .iter()
                .any(|kind| token.is_word(kind))
            {
                let before = self.at.checked_sub(2).and_then(|at| self.tokens.get(at));
                let used = before.is_some_and(|token| {
                    token.is("::") || token.is("->") || token.is("?->") || token.is_word("new")
                });
                let concrete = token.is_word("class") && !abstracted;
                if !used && let Some(class) = self.class(concrete) {
                    found.push(class);
                }
            }
            abstracted = false;
        }
        found
    }

    /// Reads the imports after `use`, also grouped ones. Those of functions and constants do no
    /// harm.
    fn imports(&mut self) {
        let mut prefix = String::new();
        while let Some(token) = self.next() {
            if token.is(";") || token.is("(") {
                return;
            }
            if token.is("}") {
                prefix.clear();
            }
            if token.kind != Kind::Word || token.is_word("function") || token.is_word("const") {
                continue;
            }
            if self.peek().is_some_and(|token| token.is("{")) {
                prefix = token.text.to_owned();
                continue;
            }
            let name = format!("{prefix}{}", token.text);
            let renamed = self.peek().is_some_and(|token| token.is_word("as"));
            let alias = if renamed {
                self.at += 1;
                self.word()
            } else {
                None
            };
            self.names.import(&name, alias);
        }
    }

    /// Passes the body of a function, so that what it declares inside is not taken for more.
    fn skip_function(&mut self) {
        let mut round = 0_usize;
        while let Some(token) = self.next() {
            if token.is("(") {
                round += 1;
            } else if token.is(")") {
                round = round.saturating_sub(1);
            } else if round == 0 && (token.is(";") || token.is("=>")) {
                return;
            } else if round == 0 && token.is("{") {
                self.skip_block();
                return;
            }
        }
    }

    /// Passes everything up to the brace that closes one already read.
    fn skip_block(&mut self) {
        let mut open = 1_usize;
        while let Some(token) = self.next() {
            if token.is("{") {
                open += 1;
            } else if token.is("}") {
                open -= 1;
                if open == 0 {
                    return;
                }
            }
        }
    }

    /// Reads attributes after `#[`: whether one of them marks a test.
    fn attributes(&mut self) -> bool {
        let mut test = false;
        let (mut open, mut first) = (1_usize, true);
        while let Some(token) = self.next() {
            if open == 1 && first && token.kind == Kind::Word {
                test |= self.names.full(token.text).eq_ignore_ascii_case(TEST);
            }
            first = open == 1 && token.is(",");
            if token.is("[") || token.is("(") || token.is("#[") {
                open += 1;
            } else if token.is("]") || token.is(")") {
                open -= 1;
                if open == 0 {
                    break;
                }
            }
        }
        test
    }

    /// Reads a class after its keyword.
    fn class(&mut self, concrete: bool) -> Option<Class> {
        let at = self.at;
        let name = self.word()?;
        let line = self.lines.of(&self.tokens[at]);
        let mut class = Class {
            name: self.names.own(name),
            concrete,
            line,
            parent: None,
            traits: Vec::new(),
            methods: Vec::new(),
        };
        loop {
            let token = self.next()?;
            if token.is_word("extends") {
                let parent = self.word();
                class.parent = parent.map(|parent| self.names.full(parent));
            } else if token.is("{") {
                break;
            } else if token.is(";") {
                return None;
            }
        }
        self.members(&mut class);
        Some(class)
    }

    fn members(&mut self, class: &mut Class) {
        let mut before = Before::default();
        while let Some(token) = self.next() {
            if token.is("}") {
                return;
            } else if token.is("{") {
                // The hooks of a property.
                self.skip_block();
                before = Before::default();
            } else if token.is(";") {
                before = Before::default();
            } else if token.is("#[") {
                before.attribute |= self.attributes();
            } else if token.kind == Kind::DocComment {
                before.annotation = annotated(token.text);
            } else if ["private", "protected", "abstract", "static"]
                .iter()
                .any(|word| token.is_word(word))
            {
                before.hidden = true;
            } else if token.is_word("use") {
                while let Some(name) = self.word() {
                    class.traits.push(self.names.full(name));
                    if self.peek().is_some_and(|token| token.is(",")) {
                        self.at += 1;
                    }
                }
            } else if token.is_word("function") {
                if self.peek().is_some_and(|token| token.is("&")) {
                    self.at += 1;
                }
                let at = self.at;
                if let Some(name) = self.word() {
                    class.methods.push(Method {
                        name: name.to_owned(),
                        line: self.lines.of(&self.tokens[at]),
                        test: before.test(name),
                        public: !before.hidden,
                    });
                }
                self.skip_function();
                before = Before::default();
            } else if token.is("=") {
                self.skip_value();
                before = Before::default();
            }
        }
    }

    /// Passes the value of a property or constant.
    fn skip_value(&mut self) {
        let mut open = 0_usize;
        while let Some(token) = self.peek() {
            if token.is("(") || token.is("[") || token.is("{") || token.is("#[") {
                open += 1;
            } else if token.is(")") || token.is("]") || token.is("}") {
                if open == 0 {
                    return;
                }
                open -= 1;
            } else if open == 0 && token.is(";") {
                return;
            }
            self.at += 1;
        }
    }
}

/// What stands before a member of a class.
#[derive(Default)]
struct Before {
    attribute: bool,
    annotation: bool,
    /// It is not public, or cannot be called on an object.
    hidden: bool,
}

impl Before {
    fn test(&self, name: &str) -> Test {
        if self.hidden {
            Test::No
        } else if self.attribute || name.starts_with("test") {
            Test::Yes
        } else if self.annotation {
            Test::Annotated
        } else {
            Test::No
        }
    }
}

/// Whether a doc comment has the tag `@test`, and not only one such as `@testdox`.
fn annotated(comment: &str) -> bool {
    comment.lines().any(|line| {
        let line = line.trim().trim_start_matches(['/', '*']).trim_start();
        line.strip_prefix("@test")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '*']))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(path: &str, source: &str) -> Vec<(usize, String)> {
        tests(Path::new(path), source)
            .into_iter()
            .map(|test| (test.line, format!("{}::{}", test.class, test.method)))
            .collect()
    }

    #[test]
    fn tests_are_methods_named_annotated_or_with_the_attribute() {
        let source = r"<?php
declare(strict_types=1);
namespace App\Tests;

use PHPUnit\Framework\Attributes as PU;
use PHPUnit\Framework\Attributes\{DataProvider, Test, Test as Check};
use PHPUnit\Framework\TestCase;

#[PU\CoversClass(Calc::class)]
final class CalcTest extends TestCase
{
    private const array LIST = ['a' => [1, 2], 'function testNo' => 1];
    public array $handlers = [];

    protected function setUp(): void { $x = new class { public function testInner() {} }; }
    public function testAdds(): void { $f = function () { return 1; }; if (true) { } }
    function testWithoutModifier() {}
    /** @test */
    public function it_adds(): void {}
    /**
     * Longer.
     * @test
     * @dataProvider sets
     */
    final public function it_subtracts(): void {}
    /** @testdox not a test */
    public function described(): void {}
    #[Test]
    public function with_attribute(): void {}
    #[DataProvider('sets'), Test] public function in_a_group(): void {}
    #[DataProvider('sets')]
    #[\PHPUnit\Framework\Attributes\Test]
    public function on_its_own_line(int $a = [1, 2][0]): void {}
    #[PU\Test]
    public function by_alias(): void {}
    #[Check]
    public function renamed(): void {}
    #[\Other\Test]
    public function other(): void {}
    #[Named(Test::class)]
    public function argument(): void {}
    private function testHidden(): void {}
    protected function testProtected(): void {}
    public static function testStatic(): void {}
    // public function testComment(): void {}
    public function helper(): string { return 'function testString() {}'; }
}

function testFunction() { class Inside extends TestCase { function testNo() {} } }
";
        let found = names("CalcTest.php", source);
        let methods: Vec<_> = found
            .iter()
            .map(|(_, id)| {
                id.strip_prefix("App\\Tests\\CalcTest::")
                    .expect("the class")
            })
            .collect();
        assert_eq!(
            methods,
            [
                "testAdds",
                "testWithoutModifier",
                "it_adds",
                "it_subtracts",
                "with_attribute",
                "in_a_group",
                "on_its_own_line",
                "by_alias",
                "renamed",
            ]
        );
        for (line, id) in found {
            let method = id.rsplit("::").next().unwrap_or_default();
            let text = source.lines().nth(line).unwrap_or_default();
            assert!(text.contains(&format!("function {method}(")), "{text}");
        }
    }

    #[test]
    fn only_classes_that_can_be_test_classes_count() {
        let method = "{ public function testX(): void {} }";
        for (path, source, expected) in [
            ("src/A.php", "class A", 0),
            ("src/A.php", "class A extends Service", 0),
            ("src/ATest.php", "class ATest", 0),
            ("src/ATest.php", "class ATest extends Base", 1),
            (
                "src/A.php",
                "final readonly class A extends KernelTestCase",
                1,
            ),
            ("tests/A.php", "class A extends Base", 1),
            (
                "tests/ATest.php",
                "abstract class ATest extends TestCase",
                0,
            ),
            ("tests/ATest.php", "trait ATest", 0),
            ("tests/ATest.php", "$a = new class extends TestCase", 0),
            (
                "tests/ATest.php",
                "$a = new readonly class extends TestCase",
                0,
            ),
        ] {
            let source = format!("<?php {source} {method}");
            assert_eq!(names(path, &source).len(), expected, "{path}: {source}");
        }
        let html = "class A extends TestCase { function testX() {} }";
        assert_eq!(names("tests/ATest.php", html), []);
    }

    #[test]
    fn parents_and_traits_have_their_full_names() {
        let source = "<?php namespace A; use B\\Base; use C\\D; use function E\\f;
            class X extends Base implements I, J { use Own, D\\Shared { Own::a as b; } use \\Root; }
            namespace Z; class Y extends Base { } interface I { function testA(); } enum E: string { case A = 'a'; }";
        let classes = classes(source);
        assert_eq!(classes[0].name, "A\\X");
        assert_eq!(classes[0].parent.as_deref(), Some("B\\Base"));
        assert_eq!(classes[0].traits, ["A\\Own", "C\\D\\Shared", "Root"]);
        assert_eq!(classes[1].name, "Z\\Y");
        assert_eq!(classes[1].parent.as_deref(), Some("Z\\Base"));
        assert_eq!(classes.len(), 4);
    }

    #[test]
    fn unfinished_and_nested_code_is_read_without_trouble() {
        for source in [
            "<?php class",
            "<?php class A",
            "<?php class A extends",
            "<?php class A extends T { function",
            "<?php class A extends T { #[",
            "<?php #[Test(",
            "<?php use A\\{B",
            "<?php }}}} ]]] )))",
        ] {
            tests(Path::new("tests/A.php"), source);
        }
        let deep = format!(
            "<?php class ATest extends T {{ function testA() {} }}",
            "{".repeat(50_000)
        );
        assert_eq!(names("ATest.php", &deep).len(), 1);
    }
}
