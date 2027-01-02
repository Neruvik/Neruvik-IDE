//! An answer of the agent: Markdown whose places in the code are links, and whose code can be
//! copied and put into the file that is open.

use super::blocks::{CodeUse, Colors, Prepared};
use super::pictures::Files;
use crate::output_links::links_in;
use crate::panes::PaneId;
use crate::theme::text;
use crate::{Ui, documentation, pal};
use egui::TextStyle;
use egui_commonmark::CommonMarkCache;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

/// What the addresses of the links to files start with.
const PLACE: &str = "neruvik-place:";

/// A file of the project that an answer names, with a line and a column from 1.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub(crate) file: PathBuf,
    pub(crate) line: usize,
    pub(crate) column: usize,
}

/// What was pressed in an answer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Pressed {
    Open(Place),
    /// Put this code into the open file.
    Insert(String),
}

/// What an answer is drawn with.
pub(crate) struct Around<'a> {
    pub(crate) syntax: &'a SyntaxSet,
    pub(crate) theme: &'a Theme,
    pub(crate) root: Option<&'a Path>,
    /// The files of the project. Only these are links.
    pub(crate) files: &'a [PathBuf],
    /// Code can be put into a file that is open.
    pub(crate) insert: bool,
}

/// A text made ready once, for as long as it stays the same.
#[derive(Default)]
pub(crate) struct Answer {
    source: String,
    prepared: Prepared,
}

impl Answer {
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        cache: &mut CommonMarkCache,
        source: &str,
        around: &Around<'_>,
    ) -> Option<Pressed> {
        if self.source != source {
            source.clone_into(&mut self.source);
            self.prepared.update(&linked(source, around.files));
        }
        self.prepared.use_code(CodeUse::Titled {
            insert: around.insert,
        });
        let colors = Colors {
            syntax: around.syntax,
            theme: around.theme,
        };
        let files = Files {
            root: around.root,
            from: Path::new(""),
        };
        let others = documentation::with_web_links(ui, |ui| {
            ui.scope(|ui| {
                // Beside a bullet, a row of text is as high as a control otherwise.
                ui.spacing_mut().interact_size.y = text::BODY;
                ui.visuals_mut().code.bg_color = pal().rail;
                // The viewer sizes headings between these two.
                let styles = &mut ui.style_mut().text_styles;
                for (style, size) in [
                    (TextStyle::Heading, text::HEADING),
                    (TextStyle::Monospace, text::SMALL),
                ] {
                    if let Some(font) = styles.get_mut(&style) {
                        font.size = size;
                    }
                }
                self.prepared
                    .draw(ui, cache, PaneId::FIRST, (&colors, files));
            });
        });
        let code = self.prepared.take_code().map(Pressed::Insert);
        code.or_else(|| {
            let place = others
                .iter()
                .find_map(|address| to(address, around.files))?;
            Some(Pressed::Open(place))
        })
    }
}

/// The file that `address` leads to: one that [`linked`] wrote, or one that the agent did.
fn to(address: &str, files: &[PathBuf]) -> Option<Place> {
    let (path, line, column) = match address.strip_prefix(PLACE) {
        Some(place) => {
            let mut parts = place.splitn(3, ':');
            let line = parts.next()?.parse().ok()?;
            let column = parts.next()?.parse().ok()?;
            (parts.next()?, line, column)
        }
        None => (address.split(['#', '?']).next()?, 1, 1),
    };
    Some(Place {
        file: PathBuf::from(known(path, files)?),
        line,
        column,
    })
}

/// The path as the project has it, if it has such a file.
fn known(path: &str, files: &[PathBuf]) -> Option<String> {
    let path = path.strip_prefix("./").unwrap_or(path);
    let known = !path.is_empty() && files.iter().any(|file| file == Path::new(path));
    known.then(|| path.to_owned())
}

/// `source` with a link around each file that it names, in its text and in short code.
fn linked<'a>(source: &'a str, files: &[PathBuf]) -> Cow<'a, str> {
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    // In a link, a picture or a block of code everything stays as it is.
    let mut inside = 0_usize;
    for (event, range) in Parser::new_ext(source, documentation::options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => inside += 1,
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock) => inside -= 1,
            Event::Code(code) if inside == 0 => {
                let resolve = |path: &str| known(path, files);
                let whole = links_in(&code, &resolve)
                    .into_iter()
                    .find(|link| link.range == (0..code.len()))
                    .map(|link| (link.file, link.line, link.column))
                    .or_else(|| known(&code, files).map(|file| (file, 1, 1)));
                if let Some(place) = whole.and_then(|place| address(&place)) {
                    let label = &source[range.clone()];
                    edits.push((range, format!("[{label}](<{place}>)")));
                }
            }
            // A text with escapes or entities is not what the source has at its place.
            Event::Text(text) if inside == 0 && source.get(range.clone()) == Some(&*text) => {
                for link in links_in(&text, &|path| known(path, files)) {
                    let label = &text[link.range.clone()];
                    let place = address(&(link.file, link.line, link.column));
                    if let Some(place) = place.filter(|_| !label.contains(['[', ']'])) {
                        let at = range.start + link.range.start..range.start + link.range.end;
                        edits.push((at, format!("[{label}](<{place}>)")));
                    }
                }
            }
            _ => {}
        }
    }
    if edits.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut text = source.to_owned();
    for (range, link) in edits.into_iter().rev() {
        text.replace_range(range, &link);
    }
    Cow::Owned(text)
}

/// The address of a place; none for a path that would end it early.
fn address((file, line, column): &(String, usize, usize)) -> Option<String> {
    let plain = !file.contains(['<', '>', '\\', '&', '\n']);
    plain.then(|| format!("{PLACE}{line}:{column}:{file}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<PathBuf> {
        ["src/cart.rs", "tests/my cart.rs", "Makefile"]
            .map(PathBuf::from)
            .to_vec()
    }

    #[test]
    fn files_of_the_project_become_links() {
        for (source, expected) in [
            (
                "See `src/cart.rs:42`.",
                "See [`src/cart.rs:42`](<neruvik-place:42:1:src/cart.rs>).",
            ),
            (
                "In src/cart.rs:42:9 it adds.",
                "In [src/cart.rs:42:9](<neruvik-place:42:9:src/cart.rs>) it adds.",
            ),
            (
                "`Makefile` has it",
                "[`Makefile`](<neruvik-place:1:1:Makefile>) has it",
            ),
        ] {
            assert_eq!(linked(source, &files()), expected);
        }
    }

    #[test]
    fn what_is_no_file_or_stands_in_code_stays() {
        for source in [
            "See `src/gone.rs:42` and `total()`.",
            "```rust\n// src/cart.rs:42\n```",
            "[here](src/cart.rs) and [src/cart.rs:3](https://example.com)",
            "At https://example.com/src/cart.rs:42 it is",
            "**bold** only",
        ] {
            assert_eq!(linked(source, &files()), source);
        }
    }

    #[test]
    fn an_address_leads_only_to_a_file_of_the_project() {
        let place = |file: &str, line, column| Place {
            file: file.into(),
            line,
            column,
        };
        let to = |address| to(address, &files());
        assert_eq!(
            to("neruvik-place:3:7:tests/my cart.rs"),
            Some(place("tests/my cart.rs", 3, 7))
        );
        assert_eq!(to("./src/cart.rs#total"), Some(place("src/cart.rs", 1, 1)));
        for address in [
            "neruvik-place:1:1:/etc/passwd",
            "neruvik-place:x",
            "../secret",
            "file:///etc/passwd",
            "",
        ] {
            assert_eq!(to(address), None, "{address}");
        }
    }
}
