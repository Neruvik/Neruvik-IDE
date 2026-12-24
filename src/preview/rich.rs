//! Paragraphs that the preview lays out itself, because they are aligned or hold images: what
//! is in them, and how they are read from Markdown.

use crate::documentation;
use egui::Align;
use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
use std::rc::Rc;

/// A paragraph, which takes the width of the column.
#[derive(Debug, PartialEq)]
pub(super) struct Paragraph {
    pub(super) align: Align,
    pub(super) items: Vec<Item>,
}

/// A part of a paragraph that looks the same and leads to the same place.
#[derive(Debug, PartialEq)]
pub(super) struct Item {
    pub(super) content: Content,
    /// The address of the link it is in.
    pub(super) link: Option<Rc<str>>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Content {
    /// Words with single spaces between them.
    Text(String, Style),
    Image(Image),
    /// The end of a line.
    Break,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Style {
    pub(super) strong: bool,
    pub(super) emphasis: bool,
    pub(super) code: bool,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Image {
    pub(super) address: String,
    /// Shown in place of an image that cannot be shown.
    pub(super) description: String,
    /// The size to show it in, where one is given.
    pub(super) width: Option<f32>,
    pub(super) height: Option<f32>,
}

impl Item {
    fn is_blank(&self) -> bool {
        match &self.content {
            Content::Text(text, _) => text.trim().is_empty(),
            Content::Image(image) => image.description.trim().is_empty(),
            Content::Break => true,
        }
    }
}

/// Puts paragraphs together, with the spaces in them as a browser shows them.
#[derive(Default)]
pub(super) struct Writer {
    pub(super) align: Align,
    pub(super) style: Style,
    link: Option<Rc<str>>,
    /// Where the items of the link begin.
    link_start: usize,
    done: Vec<Paragraph>,
    items: Vec<Item>,
    /// A space that is written once something follows it, with how it looks.
    space: Option<(Style, Option<Rc<str>>)>,
}

impl Writer {
    pub(super) fn text(&mut self, text: &str) {
        for (index, word) in text.split(|c: char| c.is_ascii_whitespace()).enumerate() {
            if index > 0 && self.space.is_none() {
                self.space = Some((self.style, self.link.clone()));
            }
            if !word.is_empty() {
                self.write_space();
                self.push_text(word, self.style, self.link.clone());
            }
        }
    }

    pub(super) fn image(&mut self, image: Image) {
        self.write_space();
        self.push(Content::Image(image));
    }

    pub(super) fn line_break(&mut self) {
        self.space = None;
        self.push(Content::Break);
    }

    /// What follows leads to `address`, unless that is empty.
    pub(super) fn start_link(&mut self, address: &str) {
        self.link = (!address.is_empty()).then(|| address.into());
        self.link_start = self.items.len();
    }

    /// Ends the link. One with nothing to read in it is described by its address.
    pub(super) fn end_link(&mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        let items = &mut self.items[self.link_start..];
        if !items.iter().all(Item::is_blank) {
            return;
        }
        let image = items.iter_mut().find_map(|item| match &mut item.content {
            Content::Image(image) => Some(image),
            _ => None,
        });
        if let Some(image) = image {
            image.description = link.to_string();
        } else {
            self.write_space();
            self.push_text(&link, self.style, Some(Rc::clone(&link)));
        }
    }

    pub(super) fn end_paragraph(&mut self) {
        self.space = None;
        if !self.items.is_empty() {
            self.done.push(Paragraph {
                align: self.align,
                items: std::mem::take(&mut self.items),
            });
        }
    }

    pub(super) fn finish(mut self) -> Vec<Paragraph> {
        self.end_paragraph();
        self.done
    }

    /// Writes the space that waits, unless it is at the start of a line.
    fn write_space(&mut self) {
        if let Some((style, link)) = self.space.take()
            && self
                .items
                .last()
                .is_some_and(|item| item.content != Content::Break)
        {
            self.push_text(" ", style, link);
        }
    }

    fn push_text(&mut self, text: &str, style: Style, link: Option<Rc<str>>) {
        if let Some(last) = self.items.last_mut()
            && last.link == link
            && let Content::Text(before, look) = &mut last.content
            && *look == style
        {
            before.push_str(text);
            return;
        }
        self.items.push(Item {
            content: Content::Text(text.to_owned(), style),
            link,
        });
    }

    fn push(&mut self, content: Content) {
        let link = self.link.clone();
        self.items.push(Item { content, link });
    }
}

/// Reads a block that is to be laid out here: HTML of the kind the preview knows, or a
/// Markdown paragraph with an image. None for all others, which are left to the viewer.
pub(super) fn read(source: &str) -> Option<Vec<Paragraph>> {
    let mut events = Parser::new_ext(source, documentation::options());
    match events.next()? {
        Event::Start(Tag::HtmlBlock) => {
            let mut html = String::new();
            for event in events.by_ref() {
                match event {
                    Event::Html(text) => html.push_str(&text),
                    Event::End(TagEnd::HtmlBlock) => break,
                    _ => return None,
                }
            }
            events.next().is_none().then_some(())?;
            super::html::read(&html)
        }
        Event::Start(Tag::Paragraph) => markdown(events),
        _ => None,
    }
}

/// The rest of a Markdown paragraph, if it has an image and nothing that only the viewer knows.
fn markdown<'a>(events: impl Iterator<Item = Event<'a>>) -> Option<Vec<Paragraph>> {
    let mut writer = Writer::default();
    let mut image: Option<Image> = None;
    // An image in the description of another counts as a part of the description.
    let mut depth = 0_usize;
    let mut found = false;
    let mut ended = false;
    for event in events {
        if ended {
            return None;
        }
        if let Some(open) = &mut image {
            match event {
                Event::Start(Tag::Image { .. }) => depth += 1,
                Event::End(TagEnd::Image) if depth > 0 => depth -= 1,
                Event::End(TagEnd::Image) => writer.image(image.take()?),
                Event::Text(text) | Event::Code(text) => open.description.push_str(&text),
                Event::SoftBreak | Event::HardBreak => open.description.push(' '),
                _ => {}
            }
            continue;
        }
        match event {
            Event::Text(text) => writer.text(&text),
            Event::Code(text) => {
                writer.style.code = true;
                writer.text(&text);
                writer.style.code = false;
            }
            Event::SoftBreak => writer.text(" "),
            Event::HardBreak => writer.line_break(),
            Event::Start(Tag::Strong) => writer.style.strong = true,
            Event::End(TagEnd::Strong) => writer.style.strong = false,
            Event::Start(Tag::Emphasis) => writer.style.emphasis = true,
            Event::End(TagEnd::Emphasis) => writer.style.emphasis = false,
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) if link_type != LinkType::Email => writer.start_link(&dest_url),
            Event::End(TagEnd::Link) => writer.end_link(),
            Event::Start(Tag::Image { dest_url, .. }) => {
                found = true;
                image = Some(Image {
                    address: dest_url.into_string(),
                    ..Image::default()
                });
            }
            Event::End(TagEnd::Paragraph) => ended = true,
            _ => return None,
        }
    }
    found.then(|| writer.finish())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The paragraphs in a short form: `_` before strong, emphasized and code text, `[...]` for
    /// an image, `|` for the end of a line and `->` before the address of a link.
    pub(in crate::preview) fn short(paragraphs: &[Paragraph]) -> Vec<Vec<String>> {
        let item = |item: &Item| {
            let mut shown = match &item.content {
                Content::Text(text, style) => {
                    let marks = usize::from(style.strong)
                        + usize::from(style.emphasis)
                        + usize::from(style.code);
                    format!("{}{text}", "_".repeat(marks))
                }
                Content::Image(image) => format!("[{}:{}]", image.description, image.address),
                Content::Break => "|".to_owned(),
            };
            if let Some(link) = &item.link {
                shown.push_str("->");
                shown.push_str(link);
            }
            shown
        };
        paragraphs
            .iter()
            .map(|paragraph| paragraph.items.iter().map(item).collect())
            .collect()
    }

    fn items(source: &str) -> Vec<String> {
        let paragraphs = read(source).unwrap_or_else(|| panic!("{source:?} is for the viewer"));
        assert_eq!(paragraphs.len(), 1, "{source:?}");
        short(&paragraphs).remove(0)
    }

    #[test]
    fn markdown_paragraphs_with_images_are_read() {
        assert_eq!(items("![A *b* `c`](d.png \"t\")\n"), ["[A b c:d.png]"]);
        assert_eq!(
            items("See **this**\n*one*: ![Logo](a.png), `x`  \nand more"),
            [
                "See ",
                "_this",
                " ",
                "_one",
                ": ",
                "[Logo:a.png]",
                ", ",
                "_x",
                "|",
                "and more"
            ]
        );
        assert_eq!(
            items("[![CI](https://a.b/c.svg)](ci.md) [docs](d.md)\n"),
            ["[CI:https://a.b/c.svg]->ci.md", " ", "docs->d.md"]
        );
        assert_eq!(items("![Logo][l]\n\n[l]: a.png\n"), ["[Logo:a.png]"]);
        assert_eq!(items("![a ![b](c.png) d](e.png)"), ["[a b d:e.png]"]);
    }

    #[test]
    fn a_link_with_nothing_to_read_is_described_by_its_address() {
        assert_eq!(items("[![](a.svg)](b.md)"), ["[b.md:a.svg]->b.md"]);
        assert_eq!(
            items("![A](a.png) [](b.md)"),
            ["[A:a.png]", " ", "b.md->b.md"]
        );
    }

    #[test]
    fn other_blocks_are_left_to_the_viewer() {
        for source in [
            "Only text with a [link](a.md).\n",
            "- ![A](a.png)\n",
            "> ![A](a.png)\n",
            "# ![A](a.png)\n",
            "| a |\n|---|\n| ![A](a.png) |\n",
            "![A](a.png) and <kbd>html</kbd>\n",
            "![A](a.png) ~~struck~~\n",
            "![A](a.png) <a@example.com>\n",
            "```\n![A](a.png)\n```\n",
            "",
        ] {
            assert_eq!(read(source), None, "{source:?}");
        }
    }
}
