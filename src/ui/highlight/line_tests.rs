//! The colors of Markdown, and what an edit colors and lays out again.

use super::*;
use crate::RunUiQuiet as _;
use crate::theme::text;
use std::sync::LazyLock;
use syntect::highlighting::ThemeSet;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
static FONT: LazyLock<FontId> = LazyLock::new(|| FontId::monospace(text::BODY));

fn grammar(name: &str) -> (&'static SyntaxReference, &'static SyntaxSet, &'static Theme) {
    let syntax = SYNTAXES.find_syntax_by_name(name).expect("a grammar");
    (syntax, &SYNTAXES, &THEMES.themes["base16-ocean.dark"])
}

fn source(name: &str) -> Source<'static> {
    let (syntax, syntax_set, theme) = grammar(name);
    Source {
        syntax,
        syntax_set,
        theme,
        font: &FONT,
        row_height: 18.0,
        gaps: &[],
        wrap: f32::INFINITY,
    }
}

/// Every character that can be seen, with its color.
type Colors = Vec<(char, Color32)>;

fn visible<'t>(tokens: impl Iterator<Item = (&'t str, Color32)>) -> Colors {
    tokens
        .flat_map(|(text, color)| text.chars().map(move |c| (c, color)))
        .filter(|(c, _)| !c.is_whitespace())
        .collect()
}

fn of_jobs(jobs: &[LayoutJob]) -> Colors {
    let sections = jobs.iter().flat_map(|job| {
        job.sections.iter().map(|section| {
            let range = section.byte_range.start.0..section.byte_range.end.0;
            (&job.text[range], section.format.color)
        })
    });
    visible(sections)
}

fn colors(text: &str, fences: Fences) -> Colors {
    of_jobs(&markdown_lines(
        text,
        grammar("Markdown"),
        (14.0, 0.0),
        fences,
    ))
}

/// The colors of the text in a file of this language.
fn colors_in(name: &str, text: &str) -> Colors {
    let (syntax, set, theme) = grammar(name);
    let mut highlighter = syntect::easy::HighlightLines::new(syntax, theme);
    let mut found = Colors::new();
    for line in LinesWithEndings::from(text) {
        let tokens = highlighter.highlight_line(line, set).expect("tokens");
        let tokens = tokens.into_iter();
        found.extend(visible(tokens.map(|(style, token)| {
            (token, syntax_color(style.foreground, pal()))
        })));
    }
    found
}

/// The parts of the text that the bundled grammar gives another color.
fn differences(text: &str) -> Vec<String> {
    let (new, old) = (colors(text, Fences::Plain), colors_in("Markdown", text));
    assert_eq!(new.len(), old.len(), "{text:?}");
    let mut found: Vec<String> = Vec::new();
    let mut before = false;
    for ((c, new), (_, old)) in new.into_iter().zip(old) {
        let differs = new != old;
        if differs && !before {
            found.push(String::new());
        }
        if differs {
            found.last_mut().expect("just added").push(c);
        }
        before = differs;
    }
    found
}

/// The color of the first place where `word` stands in the text.
fn color_of(text: &str, word: &str) -> Color32 {
    let packed = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    let before = text.find(word).expect("the word is in the text");
    let colors = colors(text, Fences::Colored);
    let start = packed(&text[..before]).chars().count();
    let found = &colors[start..start + packed(word).chars().count()];
    assert!(
        found.iter().all(|(_, color)| *color == found[0].1),
        "{word:?} in {text:?} has several colors"
    );
    found[0].1
}

fn element(element: Element) -> Color32 {
    Painter::new(&source("Markdown"), pal()).elements[element as usize]
}

#[test]
fn elements_have_the_colors_of_the_bundled_grammar() {
    for text in [
        "# Head *em* `c` [l](u)\n\n## Closed ##\n\nText.\n",
        "Some **bold**, *italic*, __b__ _i_ `code` ``a ` b`` and ~~gone~~.\n",
        "**bold *italic* `code` [link](u) \\* <b>x</b> &amp;**\n",
        "[link](a.md) [a \\* `c` **b** *i*](u\\*v) ![alt **b** `c`](p.png)\n",
        "<https://a.b> https://bare.org \\* esc &amp; &#35; and\\\nmore  \nend\n",
        "[ref][one] ![im][one]\n\n[one]: https://e.x/a\n[two]: <b.md>\n",
        "- item `c` **b** <b>x</b> &amp; \\* [l](u) # no\n\n  second\n\n  - nested\n",
        "* star\n\n+ plus\n\n1. one\n2. two\n\n- [ ] task\n- [x] done\n  goes on\n",
        "> quote **b** `c`\n> more\nlazy\n\n> - item\n",
        "---\n\n***\n\n* * *\n",
        "    indented\n    code\n\ntext\n",
        "```rust\nfn main() {}\n```\n\n~~~\ntilde\n~~~\n\n```c++,ignore\n```\n\n``` js\n```\n",
        "- a\n\n  ```rust\n  let a = 1;\n  ```\n",
        "| A | B |\n|---|---:|\n| `x` | **y** |\n",
        "<div align=\"center\">\n  <!-- note --> text\n</div>\n\nText.\n",
        "<!-- a\nb -->\n\nText <b class=\"x\">in</b> and <!-- c --> done.\n",
        "<details>\n<summary>S</summary>\n\n**in** it\n\n</details>\n",
        "Term\n: Definition\n\n2 * 3 * 4 and snake_case_name\n",
    ] {
        assert_eq!(differences(text), [""; 0], "{text:?}");
    }
}

/// The differences that `design.md` of the change `speed-up-markdown` names.
#[test]
fn only_known_details_differ_from_the_bundled_grammar() {
    for (text, differs) in [
        // The text of a heading with a line under it is part of the heading.
        ("Install\n=======\n\nSub\n---\n", &["Install", "Sub"][..]),
        ("---\ntitle: x\n---\n", &["title:x"]),
        // A title is part of its link.
        ("[l](a.md \"Title\")\n", &["\"Title\""]),
        ("[r][l]\n\n[l]: a.md 'T'\n", &["'T'"]),
        // The innermost element wins, and the parser finds the bold text inside.
        ("***both***\n", &["*", "*both*", "*"]),
        // An element is one where the preview shows one: not without a definition,
        ("[gone] and [text][gone]\n", &["[text][gone]"]),
        ("[l]\n\n[l]: a.md\n", &["[l]"]),
        // and also inside headings, quotes and lists.
        ("# A <b>x</b> &lt;\n", &["b", "b", "lt"]),
        ("- # Head\n", &["#Head"]),
        ("> <b>q</b>\n", &["b", "b"]),
        ("> ```rust\n> a\n> ```\n", &["```rust>a>```"]),
        // A footnote is no definition of a link.
        ("a[^n]\n\n[^n]: The note.\n", &["Thenote."]),
    ] {
        assert_eq!(differences(text), differs, "{text:?}");
    }
}

#[test]
fn elements_of_a_paragraph_have_the_color_of_their_kind() {
    let text = "Some **bold**, *italic* and `code` with a [link](a.md)\n";
    for (word, kind) in [
        ("Some", Element::Text),
        ("**bold**", Element::Bold),
        ("*italic*", Element::Italic),
        ("and", Element::Text),
        ("`code`", Element::Code),
        ("[link](a.md)", Element::Link),
    ] {
        assert_eq!(color_of(text, word), element(kind), "{word}");
    }
    let text = element(Element::Text);
    for kind in [
        Element::Bold,
        Element::Italic,
        Element::Code,
        Element::Link,
        Element::Heading,
    ] {
        assert_ne!(element(kind), text, "{kind:?} stands out");
    }
}

#[test]
fn marks_that_are_no_element_are_plain_text() {
    let text = "2 * 3 * 4 and snake_case_name";
    assert_eq!(color_of(text, text), element(Element::Text));
}

#[test]
fn a_heading_with_a_line_under_it_is_one() {
    let text = "Install\n=======\n";
    assert_eq!(color_of(text, text), element(Element::Heading));
}

#[test]
fn another_theme_colors_markdown_again() {
    let light = crate::theme::PALETTES
        .iter()
        .find(|palette| palette.is_light());
    let light = light.expect("a light palette");
    let text = "# Head\n\n```rust\nfn a() {}\n```\n";
    let mut switched = Highlight::default();
    switched.update_if_changed(text, &source("Markdown"));
    let dark = switched.job.sections.clone();
    switched.update_in(text, &source("Markdown"), light);
    let mut fresh = Highlight::default();
    fresh.update_in(text, &source("Markdown"), light);
    assert_ne!(switched.job.sections, dark);
    assert_eq!(switched.job.sections, fresh.job.sections);
}

/// The bundled grammar takes about 90 ms for such a line.
#[test]
fn a_line_with_much_inline_code_needs_no_grammar() {
    let line = "`code` and ".repeat(20);
    let highlight = highlighted("Markdown", &line);
    assert_eq!(highlight.lines.len(), 1);
    assert!(highlight.lines[0].after.is_none(), "a grammar was asked");
    let code = element(Element::Code);
    let colored = highlight.lines[0].parts.iter();
    assert_eq!(colored.filter(|(_, color)| *color == code).count(), 20);
}

#[test]
fn fenced_code_has_the_colors_of_its_language() {
    let code = "fn main() {\n    let a = \"b\"; // c\n}\n";
    for fence in ["rust", "rust,ignore", "rs"] {
        let text = format!("```{fence}\n{code}```\n");
        let colors = colors(&text, Fences::Colored);
        let fence = 3 + fence.len();
        let end = colors.len() - 3;
        assert_eq!(colors[fence..end], colors_in("Rust", code), "{text}");
        let plain = element(Element::Text);
        assert!(
            colors[..3]
                .iter()
                .chain(&colors[end..])
                .all(|c| c.1 == plain)
        );
    }
    for fence in ["", "unknown", "text"] {
        let text = format!("```{fence}\n{code}```\n");
        assert_eq!(color_of(&text, code), element(Element::Text), "{fence}");
    }
}

#[test]
fn fenced_code_in_a_list_or_with_other_line_breaks_is_colored() {
    let rust = colors_in("Rust", "/* a\nb */ fn c() {} // d\nlet e;\n");
    for text in [
        "- x\n\n  ```rust\n  /* a\n  b */ fn c() {} // d\n  let e;\n  ```\n",
        "x\r\n\r\n```rust\r\n/* a\r\nb */ fn c() {} // d\r\nlet e;\r\n```\r\n",
    ] {
        let colors = colors(text, Fences::Colored);
        assert_eq!(
            colors[colors.len() - 3 - rust.len()..colors.len() - 3],
            rust
        );
    }
    let quoted = colors("> ```rust\n> // a\n> fn b() {}\n> ```\n", Fences::Colored);
    let comment = colors_in("Rust", "// a");
    assert_eq!(quoted[9..12], comment);
    assert_eq!(quoted[13..15], colors_in("Rust", "fn b() {}")[..2]);
}

#[test]
fn a_fence_without_an_end_colors_what_follows_as_code() {
    let open = "```rust\nfn a() {}\n\n# b\n";
    assert_eq!(
        colors(open, Fences::Colored)[7..],
        colors_in("Rust", "fn a() {}\n\n# b\n")
    );
    let closed = "```rust\nfn a() {}\n```\n\n# b\n";
    assert_eq!(color_of(closed, "# b"), element(Element::Heading));
}

#[test]
fn fenced_markdown_has_colors_but_not_the_fences_in_it() {
    let inner = "# Head\n\nSome `code`.\n\n```rust\nfn a() {}\n```\n";
    let text = format!("~~~~markdown\n{inner}~~~~\n");
    let shown = colors(&text, Fences::Colored);
    assert_eq!(shown[12..shown.len() - 4], colors(inner, Fences::Plain));
    assert_eq!(color_of(&text, "# Head"), element(Element::Heading));
    assert_eq!(color_of(&text, "fn a() {}"), element(Element::Text));
}

#[test]
fn read_only_markdown_has_the_colors_of_the_editor() {
    let text = "# Head\n\n`code`\n\n```rust\nfn a() {}\n```\n";
    let lines = colored_lines(text, grammar("Markdown"), (12.0, 16.0));
    assert_eq!(lines.len(), 7);
    assert_eq!(of_jobs(&lines), colors(text, Fences::Colored));
    assert!((lines[0].sections[0].leading_space - 16.0).abs() < f32::EPSILON);
    let whole = colored_text(text, grammar("Markdown"), 12.0);
    assert_eq!(whole.text, text.trim_end());
    assert_eq!(of_jobs(&[whole]), colors(text, Fences::Plain));
}

fn highlighted(name: &str, text: &str) -> Highlight {
    let mut highlight = Highlight::default();
    highlight.update_if_changed(text, &source(name));
    highlight
}

/// Numbers that are the same in every run.
fn sequence() -> impl FnMut(usize) -> usize {
    let mut seed: u64 = 12345;
    move |bound| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).expect("fits") % bound.max(1)
    }
}

const MARKDOWN: &str = "# Head *em*\n\nSome **bold** `code` [l](u) <b>x</b> &amp; \\*.\n\n\
    - item\n  - nested\n\n  ```php\n  <?php /** @var int $a */ $a = 'b';\n  ```\n\n\
    > quote\n> ```rust\n> /* a\n> b */ fn c() {}\n> ```\n\n\
    ```rust\nfn a() -> &str {\n    /* one\n    two */ \"naïve\"\n}\n```\n\n\
    <div a=\"b\">\n<!-- c\nd -->\n</div>\n\n| A | B |\n|---|---|\n| 1 | `2` |\n\n\
    ~~~markdown\n# In\n<!-- x\ny -->\n```rust\nfn b() {}\n```\n~~~\n\nInstall\n===\n\n\
    [l]: a.md\r\n\r\n```js\r\nlet a; // b\r\nlet c;\r\n```\r\n";

#[test]
fn random_edits_give_the_colors_of_a_new_text() {
    let inserts = [
        "`",
        "```",
        "\n",
        "*",
        "**",
        "# ",
        "- ",
        "> ",
        "<!--",
        "-->",
        "/*",
        "*/",
        "\"",
        "<",
        "]",
        "[l]",
        "\\",
        "  ",
        "\n\n",
        "```rust\n",
        "~~~\n",
        "&amp;",
        "\t",
        "\r\n",
        "é",
        "|",
        "===\n",
    ];
    let mut text = MARKDOWN.repeat(2);
    let mut next = sequence();
    let mut edited = highlighted("Markdown", &text);
    for step in 0..400 {
        let mut at = next(text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        if next(3) == 0 {
            let mut end = (at + 1 + next(12)).min(text.len());
            while !text.is_char_boundary(end) {
                end += 1;
            }
            text.replace_range(at..end.max(at), "");
        } else {
            text.insert_str(at, inserts[next(inserts.len())]);
        }
        edited.update_if_changed(&text, &source("Markdown"));
        let fresh = highlighted("Markdown", &text);
        assert_eq!(edited.job, fresh.job, "step {step}: {text:?}");
        assert_eq!(
            edited.job.text, text,
            "step {step}: every character is kept"
        );
        assert_eq!(edited.rows, fresh.rows, "step {step}");
        assert_eq!(edited.inert, fresh.inert, "step {step}");
    }
}

#[test]
fn a_fence_that_was_opened_and_deleted_leaves_the_colors_as_they_were() {
    let text = MARKDOWN.repeat(5);
    let mut highlight = highlighted("Markdown", &text);
    let before = highlight.job.sections.clone();
    highlight.update_if_changed(&format!("```\n{text}"), &source("Markdown"));
    assert_ne!(highlight.job.sections, before);
    highlight.update_if_changed(&text, &source("Markdown"));
    assert_eq!(highlight.job.sections, before);
}

#[test]
fn strings_and_comments_of_html_and_fenced_code_are_inert() {
    let text = "a (b) \"c\"\n\n<!-- ( -->\n\n```rust\nf(\")\"); // (\n```\n";
    let highlight = highlighted("Markdown", text);
    let covered: String = text
        .chars()
        .enumerate()
        .filter(|(offset, _)| highlight.inert.iter().any(|range| range.contains(offset)))
        .map(|(_, character)| character)
        .collect();
    assert_eq!(covered, "<!-- ( -->\")\"// (\n");
}

#[test]
fn a_character_in_a_long_block_colors_only_its_line_again() {
    let code = |changed: &str| -> String {
        let lines = (0..1000).map(|n| match n {
            500 => format!("let a{n} = \"{changed}\";\n"),
            _ => format!("let a{n} = \"b\"; // c */\n"),
        });
        format!(
            "# Head\n\n```rust\n{}```\n\nEnd.\n",
            lines.collect::<String>()
        )
    };
    let mut highlight = highlighted("Markdown", &code("b"));
    assert_eq!(highlight.work.colored, 1006);
    highlight.update_if_changed(&code("bc"), &source("Markdown"));
    assert_eq!(highlight.work.colored, 1007);
    // A comment that is not closed ends in the next line.
    highlight.update_if_changed(&code("\"; /* "), &source("Markdown"));
    assert_eq!(highlight.work.colored, 1009);
}

/// What there is to compare in a galley: its rows, except for the job they come from.
fn assert_same_layout(galley: &Galley, whole: &Galley, what: &str) {
    assert_eq!(galley.job, whole.job, "{what}");
    assert_eq!(galley.rows.len(), whole.rows.len(), "{what}");
    for (index, (row, expected)) in galley.rows.iter().zip(&whole.rows).enumerate() {
        assert_eq!(row, expected, "{what}, row {index}");
    }
    assert_eq!(galley, whole, "{what}");
}

const RUST: &str = "/* one\ntwo\n\nthree */ fn long_name(first: u32, second: u32) -> String {\n\
    \tlet text = \"naïve 🦀\"; // note\n\n    text\n}\n";
const PHP: &str =
    "<?php\n/** @var int $a */\n$a = 'one\ntwo';\n\n# note\nfunction f() { return 1; }\n";

#[test]
fn joined_lines_look_like_the_whole_text_laid_out() {
    let ctx = egui::Context::default();
    let long = "word ".repeat(60);
    let texts = [
        ("Markdown", MARKDOWN.to_owned()),
        ("Markdown", format!("{long}\n\n- {long}\n")),
        ("Markdown", String::new()),
        ("Markdown", "\n".to_owned()),
        ("Markdown", "\n\n\n".to_owned()),
        ("Rust", RUST.to_owned()),
        ("PHP", PHP.to_owned()),
    ];
    let folds: &[(usize, f32)] = &[(0, 7.5), (3, 30.0), (6, 20.0), (7, 12.0), (11, 9.0)];
    for (name, text) in texts {
        for text in [text.trim_end_matches('\n'), &text] {
            for (gaps, wrap) in [
                (&[][..], f32::INFINITY),
                (&[], 120.4),
                (folds, f32::INFINITY),
                (folds, 120.4),
            ] {
                let mut highlight = Highlight::default();
                let source = Source {
                    gaps,
                    wrap,
                    ..source(name)
                };
                let what = format!("{name} {text:?}, wrap {wrap}, {} gaps", gaps.len());
                let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                    let galley = highlight.galley(ui, text, &source);
                    let job = (*highlight.job).clone();
                    let whole = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    assert_same_layout(&galley, &whole, &what);
                });
            }
        }
    }
}

/// Draws one frame after another, and tells how many lines each of them laid out.
struct Frames {
    ctx: egui::Context,
    highlight: Highlight,
}

impl Frames {
    fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            highlight: Highlight::default(),
        }
    }

    fn laid_out(&mut self, text: &str, source: &Source<'_>) -> usize {
        let before = self.highlight.work.laid_out;
        let highlight = &mut self.highlight;
        let _ = self.ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            let galley = highlight.galley(ui, text, source);
            let job = (*highlight.job).clone();
            let whole = ui.fonts_mut(|fonts| fonts.layout_job(job));
            assert_same_layout(&galley, &whole, "the frame");
        });
        self.highlight.work.laid_out - before
    }
}

#[test]
fn an_edit_after_a_pause_lays_out_only_its_line() {
    for (name, text) in [("Markdown", MARKDOWN), ("Rust", RUST), ("PHP", PHP)] {
        let text = text.repeat(20);
        let lines = text.lines().count();
        let mut frames = Frames::new();
        assert_eq!(frames.laid_out(&text, &source(name)), lines, "{name}");
        for _ in 0..5 {
            assert_eq!(frames.laid_out(&text, &source(name)), 0, "{name}");
        }
        // The last line of its kind, so that nothing after it changes.
        let end = text.trim_end().rfind('\n').expect("many lines") + 1;
        let typed = format!("{} {}", &text[..end], &text[end..]);
        assert_eq!(frames.laid_out(&typed, &source(name)), 1, "{name}");
    }
}

#[test]
fn lines_at_the_ends_are_laid_out_again_when_they_get_neighbors() {
    let mut frames = Frames::new();
    assert_eq!(frames.laid_out("a\nb\n", &source("Rust")), 2);
    assert_eq!(frames.laid_out("new\na\nb\n", &source("Rust")), 2);
    assert_eq!(frames.laid_out("new\na\nb\nc\n", &source("Rust")), 2);
    assert_eq!(frames.laid_out("new\na\nb\n", &source("Rust")), 1);
}

#[test]
fn a_fold_lays_out_only_its_line() {
    let mut frames = Frames::new();
    let text = "one\ntwo\nthree\n";
    frames.laid_out(text, &source("Rust"));
    let gaps = [(5, 30.0)];
    let folded = Source {
        gaps: &gaps,
        ..source("Rust")
    };
    assert_eq!(frames.laid_out(text, &folded), 1);
    // The fold moves with its line.
    let gaps = [(6, 30.0)];
    let moved = Source {
        gaps: &gaps,
        ..source("Rust")
    };
    assert_eq!(frames.laid_out("xone\ntwo\nthree\n", &moved), 1);
    assert_eq!(frames.laid_out("xone\ntwo\nthree\n", &source("Rust")), 1);
}

#[test]
fn what_concerns_every_line_lays_out_all_of_them() {
    let text = RUST.repeat(5);
    let lines = text.lines().count();
    let mut frames = Frames::new();
    frames.ctx.set_theme(egui::Theme::Dark);
    frames.laid_out(&text, &source("Rust"));
    let font = FontId::monospace(text::TITLE);
    let larger = Source {
        font: &font,
        ..source("Rust")
    };
    assert_eq!(frames.laid_out(&text, &larger), lines, "font");
    let higher = Source {
        row_height: 30.0,
        ..source("Rust")
    };
    assert_eq!(frames.laid_out(&text, &higher), lines, "row height");
    let wrapped = Source {
        wrap: 100.0,
        ..source("Rust")
    };
    assert_eq!(frames.laid_out(&text, &wrapped), lines, "font and wrap");
    let narrower = Source {
        wrap: 90.0,
        ..source("Rust")
    };
    assert_eq!(frames.laid_out(&text, &narrower), lines, "wrap");
    frames.ctx.set_pixels_per_point(2.0);
    assert_eq!(frames.laid_out(&text, &narrower), lines, "scale");
    frames.ctx.set_theme(egui::Theme::Light);
    assert_eq!(frames.laid_out(&text, &narrower), lines, "atlas");
    frames.highlight.palette = "another";
    assert_eq!(frames.laid_out(&text, &narrower), lines, "palette");
    assert_eq!(frames.laid_out(&text, &narrower), 0, "nothing");
}
