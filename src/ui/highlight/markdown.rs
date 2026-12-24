//! Which part of a Markdown text is which element, found by the parser of the preview.
//!
//! The Markdown grammar bundled with syntect needs seconds for lines with much inline code.
//! `pulldown-cmark` reads the whole text in a few milliseconds, and leaves only HTML and fenced
//! code to the grammars.

use super::Languages;
use crate::documentation;
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use std::ops::Range;
use syntect::parsing::{Scope, ScopeStack};

/// An element of a Markdown text with a color of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Element {
    Text,
    Heading,
    Bold,
    Italic,
    Code,
    Link,
    Image,
    List,
    Quote,
    /// A character that a backslash keeps from being a mark.
    Escape,
    /// The name of a language after a fence.
    Language,
    /// A line across the page.
    Rule,
}

impl Element {
    pub(super) const ALL: [Self; 12] = [
        Self::Text,
        Self::Heading,
        Self::Bold,
        Self::Italic,
        Self::Code,
        Self::Link,
        Self::Image,
        Self::List,
        Self::Quote,
        Self::Escape,
        Self::Language,
        Self::Rule,
    ];

    /// The scopes that the bundled grammar gives the element, which themes color.
    pub(super) fn scopes(self) -> ScopeStack {
        let own = match self {
            Self::Text => "",
            Self::Heading => "markup.heading.markdown entity.name.section.markdown",
            Self::Bold => "markup.bold.markdown",
            Self::Italic => "markup.italic.markdown",
            Self::Code => "markup.raw.inline.markdown",
            Self::Link => "meta.link.inline.markdown",
            Self::Image => "meta.image.inline.markdown",
            Self::List => "markup.list.unnumbered.markdown",
            Self::Quote => "markup.quote.markdown",
            Self::Escape => "constant.character.escape.markdown",
            Self::Language => "constant.other.language-name.markdown",
            Self::Rule => "meta.separator.thematic-break.markdown",
        };
        let scopes = std::iter::once("text.html.markdown").chain(own.split_whitespace());
        ScopeStack::from_vec(scopes.filter_map(|scope| Scope::new(scope).ok()).collect())
    }
}

/// What decides the colors of a piece of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Element(Element),
    /// Text in a language that has a grammar.
    Embedded {
        language: Scope,
        /// The element around it, whose color shows where the grammar gives none.
        within: Option<Element>,
        /// Whether the grammar starts here, or goes on from the line above.
        starts: bool,
    },
}

/// A part of a line, as a range of its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Piece {
    pub(super) range: Range<usize>,
    pub(super) kind: Kind,
}

/// What fenced code looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fences {
    /// In the colors of its language.
    Colored,
    /// In one color, for a text that is fenced code itself.
    Plain,
}

/// The pieces of every line of a text, in order. They leave out nothing.
#[derive(Debug, Default)]
pub(super) struct Pieces {
    all: Vec<Piece>,
    /// Where the pieces of each line end in `all`.
    ends: Vec<usize>,
}

impl Pieces {
    pub(super) fn of(text: &str, languages: &mut Languages<'_>, fences: Fences) -> Self {
        let mut pieces = Self::default();
        let mut start = 0;
        for span in spans(text, languages, fences) {
            for (range, kind) in span.lines(text) {
                pieces.push(range.start - start..range.end - start, kind);
                if text[..range.end].ends_with('\n') {
                    pieces.ends.push(pieces.all.len());
                    start = range.end;
                }
            }
        }
        if start < text.len() {
            pieces.ends.push(pieces.all.len());
        }
        pieces
    }

    /// Whole lines in the language of a file.
    pub(super) fn of_code<'t>(lines: impl Iterator<Item = &'t str>, language: Scope) -> Self {
        let all: Vec<_> = lines
            .enumerate()
            .map(|(index, line)| Piece {
                range: 0..line.len(),
                kind: Kind::Embedded {
                    language,
                    within: None,
                    starts: index == 0,
                },
            })
            .collect();
        let ends = (1..=all.len()).collect();
        Self { all, ends }
    }

    pub(super) fn lines(&self) -> impl Iterator<Item = &[Piece]> {
        let starts = std::iter::once(&0).chain(&self.ends);
        starts
            .zip(&self.ends)
            .map(|(start, end)| &self.all[*start..*end])
    }

    /// Adds a piece of the current line, to the one before it if both look the same.
    fn push(&mut self, range: Range<usize>, kind: Kind) {
        if range.start > 0
            && matches!(kind, Kind::Element(_))
            && let Some(last) = self.all.last_mut()
            && last.kind == kind
        {
            last.range.end = range.end;
        } else {
            self.all.push(Piece { range, kind });
        }
    }
}

/// A part of the text, which can go over several lines.
#[derive(Debug)]
struct Span {
    range: Range<usize>,
    kind: Kind,
}

impl Span {
    /// The part of the span in each line, with the line's end.
    fn lines<'t>(&self, text: &'t str) -> impl Iterator<Item = (Range<usize>, Kind)> + use<'t> {
        let (mut from, kind) = (self.range.start, self.kind);
        text[self.range.clone()]
            .split_inclusive('\n')
            .enumerate()
            .map(move |(index, part)| {
                let range = from..from + part.len();
                from = range.end;
                let kind = match kind {
                    Kind::Embedded {
                        language, within, ..
                    } if index > 0 => Kind::Embedded {
                        language,
                        within,
                        starts: false,
                    },
                    kind => kind,
                };
                (range, kind)
            })
    }
}

/// Follows the elements that the parser opens and closes along the text.
struct Walker<'t> {
    text: &'t str,
    /// Everything before this place has a span.
    at: usize,
    /// The elements around that place, the innermost last.
    open: Vec<Element>,
    /// The definitions of links that were not reached yet, the first one last.
    definitions: Vec<Range<usize>>,
    spans: Vec<Span>,
}

fn spans(text: &str, languages: &mut Languages<'_>, fences: Fences) -> Vec<Span> {
    let parser = Parser::new_ext(text, documentation::options());
    let mut definitions: Vec<_> = parser
        .reference_definitions()
        .iter()
        .map(|(_, definition)| definition.span.clone())
        .collect();
    definitions.sort_unstable_by_key(|span| std::cmp::Reverse(span.start));
    let mut walker = Walker {
        text,
        at: 0,
        open: Vec::new(),
        definitions,
        spans: Vec::new(),
    };
    let mut events = parser.into_offset_iter();
    // Whether the next piece of HTML begins a block, or stands in a line of text.
    let mut html_starts = true;
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::CodeBlock(fence)) => {
                let code = code_lines(text, &mut events);
                walker.code_block(range, &fence, &code, (languages, fences));
            }
            Event::Start(Tag::FootnoteDefinition(_)) => walker.footnote(range),
            Event::Start(tag) => {
                walker.fill(range.start);
                walker.open.extend(element(&tag));
            }
            Event::End(end) => {
                walker.fill(range.end);
                if closes_element(end) {
                    walker.open.pop();
                }
                html_starts = true;
            }
            Event::Text(shown) => walker.words(&shown, range, languages),
            Event::Code(_) => walker.element(range, Element::Code),
            Event::Rule => walker.element(range, Element::Rule),
            Event::HardBreak if text[range.clone()].starts_with('\\') => {
                walker.element(range.start..range.start + 1, Element::Escape);
            }
            Event::Html(_) => {
                walker.html(range, languages, html_starts);
                html_starts = false;
            }
            Event::InlineHtml(_) => walker.html(range, languages, true),
            _ => {}
        }
    }
    walker.fill(text.len());
    walker.spans
}

/// The element that a tag opens, if it has a color.
fn element(tag: &Tag<'_>) -> Option<Element> {
    Some(match tag {
        Tag::Heading { .. } => Element::Heading,
        Tag::BlockQuote(_) => Element::Quote,
        Tag::List(_) => Element::List,
        Tag::Emphasis => Element::Italic,
        Tag::Strong => Element::Bold,
        Tag::Link { .. } => Element::Link,
        Tag::Image { .. } => Element::Image,
        _ => return None,
    })
}

/// Whether the tag that ends here is one that [`element`] knows.
fn closes_element(end: TagEnd) -> bool {
    matches!(
        end,
        TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::List(_)
            | TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Link
            | TagEnd::Image
    )
}

/// The code of the block that was just opened, a range for each line, and the events up to its
/// end. The marks of a quote and the indentation in a list are not part of the lines.
fn code_lines<'t>(
    text: &str,
    events: &mut impl Iterator<Item = (Event<'t>, Range<usize>)>,
) -> Vec<Range<usize>> {
    let mut lines: Vec<Range<usize>> = Vec::new();
    for (event, range) in events {
        match event {
            Event::End(TagEnd::CodeBlock) => break,
            Event::Text(_) => {
                let mut from = range.start;
                for part in text[range].split_inclusive('\n') {
                    let end = from + part.len();
                    match lines.last_mut() {
                        // The parser leaves out the first half of a line break of Windows.
                        Some(last) if !text[last.clone()].contains('\n') => last.end = end,
                        _ => lines.push(from..end),
                    }
                    from = end;
                }
            }
            _ => {}
        }
    }
    lines
}

impl Walker<'_> {
    /// Gives the text up to `end` the element around it, and definitions of links their own.
    fn fill(&mut self, end: usize) {
        let around = self.around();
        while let Some(definition) = self.definitions.pop_if(|next| next.start < end) {
            self.span(definition.start, Kind::Element(around));
            self.span(definition.end, Kind::Element(Element::Link));
        }
        self.span(end, Kind::Element(around));
    }

    fn around(&self) -> Element {
        self.open.last().copied().unwrap_or(Element::Text)
    }

    /// Everything up to `end` that has no span yet is of this kind.
    fn span(&mut self, end: usize, kind: Kind) {
        if end > self.at {
            self.spans.push(Span {
                range: self.at..end,
                kind,
            });
            self.at = end;
        }
    }

    fn piece(&mut self, range: Range<usize>, kind: Kind) {
        self.fill(range.start);
        self.span(range.end, kind);
    }

    fn element(&mut self, range: Range<usize>, element: Element) {
        self.piece(range, Kind::Element(element));
    }

    fn html(&mut self, range: Range<usize>, languages: &Languages<'_>, starts: bool) {
        if let Some(language) = languages.html() {
            let kind = Kind::Embedded {
                language,
                within: Some(self.around()),
                starts,
            };
            self.piece(range, kind);
        }
    }

    /// Words, in which only a character after a backslash and one written by its name stand out.
    fn words(&mut self, shown: &str, range: Range<usize>, languages: &Languages<'_>) {
        let source = &self.text[range.clone()];
        let escaped = range.start > self.at
            && self.text[..range.start].ends_with('\\')
            && source.starts_with(|c: char| c.is_ascii_punctuation());
        if escaped {
            self.element(range.start - 1..range.start + 1, Element::Escape);
        } else if source != shown && source.starts_with('&') && source.ends_with(';') {
            self.html(range, languages, true);
        }
    }

    /// The label of a footnote looks like the one of a link's definition.
    fn footnote(&mut self, range: Range<usize>) {
        let label = self.text[range.clone()]
            .find("]:")
            .map_or(range.start, |at| range.start + at + 2);
        self.element(range.start..label, Element::Link);
    }

    fn code_block(
        &mut self,
        block: Range<usize>,
        fence: &CodeBlockKind<'_>,
        code: &[Range<usize>],
        (languages, fences): (&mut Languages<'_>, Fences),
    ) {
        if let CodeBlockKind::Fenced(fence) = fence {
            self.language_name(block.clone());
            if fences == Fences::Colored {
                match languages.of_fence(fence) {
                    Some(language) if languages.is_markdown(language) => {
                        self.markdown_lines(code, languages);
                    }
                    Some(language) => self.code_lines(code, language),
                    None => {}
                }
            }
        }
        self.fill(block.end);
    }

    /// The word right after the marks of a fence.
    fn language_name(&mut self, block: Range<usize>) {
        let fence = &self.text[block.clone()];
        let name = fence.trim_start_matches(['`', '~']);
        let start = block.start + fence.len() - name.len();
        let length = name
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
            .unwrap_or(name.len());
        self.element(start..start + length, Element::Language);
    }

    fn code_lines(&mut self, code: &[Range<usize>], language: Scope) {
        for (index, line) in code.iter().enumerate() {
            let kind = Kind::Embedded {
                language,
                within: None,
                starts: index == 0,
            };
            self.piece(line.clone(), kind);
        }
    }

    /// Colors fenced Markdown like a text of its own, but fences in it in one color.
    fn markdown_lines(&mut self, code: &[Range<usize>], languages: &mut Languages<'_>) {
        let own: String = code.iter().map(|line| &self.text[line.clone()]).collect();
        let pieces = Pieces::of(&own, languages, Fences::Plain);
        for (line, pieces) in code.iter().zip(pieces.lines()) {
            for piece in pieces {
                let range = line.start + piece.range.start..line.start + piece.range.end;
                self.piece(range, piece.kind);
            }
        }
    }
}
