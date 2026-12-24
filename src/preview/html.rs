//! Reads the HTML that READMEs begin with: aligned paragraphs of text, links and images. It
//! knows a few tags and repairs nothing: what it does not know is left to be shown as written.

use super::rich::{Image, Paragraph, Writer};
use egui::Align;

/// The elements that hold others, by the names of their tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Element {
    P,
    Div,
    Strong,
    B,
    Em,
    I,
    Code,
    A,
}

impl Element {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "p" => Self::P,
            "div" => Self::Div,
            "strong" => Self::Strong,
            "b" => Self::B,
            "em" => Self::Em,
            "i" => Self::I,
            "code" => Self::Code,
            "a" => Self::A,
            _ => return None,
        })
    }

    fn is_block(self) -> bool {
        matches!(self, Self::P | Self::Div)
    }
}

/// A tag, without the brackets.
struct Tag {
    /// In small letters, as are the names of the attributes.
    name: String,
    closes: bool,
    attributes: Vec<(String, String)>,
}

impl Tag {
    /// The first attribute with this name, which is the one that counts.
    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.as_str())
    }

    /// A length in pixels.
    fn pixels(&self, name: &str) -> Option<f32> {
        let value = self.attribute(name)?.trim();
        let pixels: u16 = value.strip_suffix("px").unwrap_or(value).parse().ok()?;
        (pixels > 0).then(|| f32::from(pixels))
    }
}

/// The paragraphs in a block of HTML; none if it holds anything but the known tags, or if they
/// are not closed in order.
pub(super) fn read(html: &str) -> Option<Vec<Paragraph>> {
    let mut writer = Writer::default();
    // The open elements, with the alignment around each.
    let mut open: Vec<(Element, Align)> = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        writer.text(&decoded(&rest[..at]));
        rest = &rest[at + 1..];
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) {
            writer.text("<");
            continue;
        }
        let (tag, after) = tag(rest)?;
        rest = after;
        if tag.closes {
            close(&tag, &mut open, &mut writer)?;
        } else {
            start(&tag, &mut open, &mut writer)?;
        }
    }
    writer.text(&decoded(rest));
    open.is_empty().then(|| writer.finish())
}

fn start(tag: &Tag, open: &mut Vec<(Element, Align)>, writer: &mut Writer) -> Option<()> {
    match tag.name.as_str() {
        "br" => {
            writer.line_break();
            return Some(());
        }
        "img" => {
            let text = |name| tag.attribute(name).unwrap_or_default();
            writer.image(Image {
                address: text("src").trim().to_owned(),
                description: text("alt").split_whitespace().collect::<Vec<_>>().join(" "),
                width: tag.pixels("width"),
                height: tag.pixels("height"),
            });
            return Some(());
        }
        _ => {}
    }
    let element = Element::named(&tag.name)?;
    let nested = open.iter().any(|(outer, _)| *outer == element);
    let allowed = match element {
        // A browser would end the elements around these.
        Element::P | Element::Div => open.iter().all(|(outer, _)| *outer == Element::Div),
        Element::A => !nested,
        _ => true,
    };
    if !allowed {
        return None;
    }
    open.push((element, writer.align));
    if element.is_block() {
        writer.end_paragraph();
        writer.align = match tag
            .attribute("align")
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("left") => Align::Min,
            Some("center") => Align::Center,
            Some("right") => Align::Max,
            _ => writer.align,
        };
    }
    if element == Element::A {
        writer.start_link(tag.attribute("href").unwrap_or_default().trim());
    }
    set_style(open, writer);
    Some(())
}

fn close(tag: &Tag, open: &mut Vec<(Element, Align)>, writer: &mut Writer) -> Option<()> {
    let element = Element::named(&tag.name)?;
    let (_, align) = open.pop_if(|(last, _)| *last == element)?;
    if element == Element::A {
        writer.end_link();
    }
    if element.is_block() {
        writer.end_paragraph();
        writer.align = align;
    }
    set_style(open, writer);
    Some(())
}

fn set_style(open: &[(Element, Align)], writer: &mut Writer) {
    let inside = |elements: &[Element]| open.iter().any(|(outer, _)| elements.contains(outer));
    writer.style.strong = inside(&[Element::Strong, Element::B]);
    writer.style.emphasis = inside(&[Element::Em, Element::I]);
    writer.style.code = inside(&[Element::Code]);
}

/// Reads a tag whose `<` was read already, and returns what follows it. None for a comment, a
/// declaration, and a tag that is cut off or malformed.
fn tag(text: &str) -> Option<(Tag, &str)> {
    let (closes, text) = match text.strip_prefix('/') {
        Some(text) => (true, text),
        None => (false, text),
    };
    let end = text.find(|c: char| !c.is_ascii_alphanumeric())?;
    let mut tag = Tag {
        name: text[..end].to_ascii_lowercase(),
        closes,
        attributes: Vec::new(),
    };
    let mut rest = &text[end..];
    loop {
        let trimmed = rest.trim_ascii_start();
        if let Some(after) = trimmed.strip_prefix('>') {
            return Some((tag, after));
        }
        if let Some(after) = trimmed.strip_prefix("/>") {
            // Other elements stay open in spite of the slash, which is hardly what was meant.
            let ends = !closes && matches!(tag.name.as_str(), "br" | "img");
            return ends.then_some((tag, after));
        }
        // An attribute, after a space.
        if closes || trimmed.len() == rest.len() {
            return None;
        }
        let end = trimmed.find(|c: char| c.is_ascii_whitespace() || "=/><\"'".contains(c))?;
        if end == 0 {
            return None;
        }
        let name = trimmed[..end].to_ascii_lowercase();
        rest = &trimmed[end..];
        let mut value = "";
        if let Some(after) = rest.trim_ascii_start().strip_prefix('=') {
            (value, rest) = attribute_value(after.trim_ascii_start())?;
        }
        tag.attributes.push((name, decoded(value)));
    }
}

/// The value at the start of `text`, in quotes or not, and what follows it.
fn attribute_value(text: &str) -> Option<(&str, &str)> {
    for quote in ['"', '\''] {
        if let Some(text) = text.strip_prefix(quote) {
            return text.split_once(quote);
        }
    }
    let end = text.find(|c: char| c.is_ascii_whitespace() || c == '>')?;
    let value = &text[..end];
    (!value.is_empty() && !value.contains(['"', '\'', '<', '`'])).then(|| text.split_at(end))
}

/// `text` with its character references replaced. An unknown one stays as it is, as does an
/// `&` in an address.
fn decoded(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        result.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = rest[1..]
            .split_once(';')
            .and_then(|(name, after)| Some((character(name)?, after)));
        if let Some((character, after)) = known {
            result.push(character);
            rest = after;
        } else {
            result.push('&');
            rest = &rest[1..];
        }
    }
    result.push_str(rest);
    result
}

fn character(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(digits) => u32::from_str_radix(digits, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|c| !c.is_control());
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "middot" => '·',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::rich::{self, Content, tests::short};
    use super::*;

    fn items(html: &str) -> Vec<Vec<String>> {
        short(&read(html).unwrap_or_else(|| panic!("{html:?} is not read")))
    }

    #[test]
    fn text_is_read_with_its_styles() {
        assert_eq!(
            items("<p>\n  <strong>Fast.</strong><br>\n  Safe &amp; small.\n</p>\n"),
            [["_Fast.", "|", "Safe & small."]]
        );
        assert_eq!(
            items(
                "<P><b>a</b> <em>b</em><i>c</i>, <code>d  e</code> <strong><i>f</i></strong></P>"
            ),
            [["_a", " ", "_bc", ", ", "_d e", " ", "__f"]]
        );
        assert_eq!(
            items("a < b <br/> c<br />d"),
            [["a < b", "|", "c", "|", "d"]]
        );
    }

    #[test]
    fn paragraphs_have_the_alignment_around_them() {
        use Align::{Center, Max, Min};
        let read = read(
            "<div align=center>a<p>b</p><p align='RIGHT'>c</p><div align=\"left\">d</div>e</div>f",
        )
        .expect("known tags");
        let found: Vec<_> = read.iter().map(|paragraph| paragraph.align).collect();
        assert_eq!(found, [Center, Center, Max, Min, Center, Min]);
        assert_eq!(items("<p></p>"), Vec::<Vec<String>>::new());
    }

    #[test]
    fn links_and_images_are_read() {
        assert_eq!(
            items(
                "<a href=\"b.md\" target=_blank><img alt='The  logo' src=a.png?x&sort=1></a> ·\n\
                 <a href=\"https://a.b/?c=1&amp;d=2\">x</a>"
            ),
            [[
                "[The logo:a.png?x&sort=1]->b.md",
                " · ",
                "x->https://a.b/?c=1&d=2"
            ]]
        );
        assert_eq!(items("<a href=b.md></a>"), [["b.md->b.md"]]);
        assert_eq!(items("<a name=top></a>x"), [["x"]]);
        let sized =
            read("<img width=\"720\" height=30px><img width=50% height=0>").expect("images");
        let sizes: Vec<_> = sized[0]
            .items
            .iter()
            .map(|item| match &item.content {
                Content::Image(image) => (image.width, image.height),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(sizes, [(Some(720.0), Some(30.0)), (None, None)]);
    }

    #[test]
    fn character_references_are_replaced_once() {
        for (text, shown) in [
            ("&lt;p&gt; &quot;&apos;", "<p> \"'"),
            ("&#65;&#x42;&#X43;", "ABC"),
            ("a&nbsp;b &middot; &copy;", "a\u{a0}b · ©"),
            ("&amp;lt;", "&lt;"),
            (
                "&unknown; & &; &#0; &#xD800; &#x;",
                "&unknown; & &; &#0; &#xD800; &#x;",
            ),
            ("a&b=1;c", "a&b=1;c"),
            ("&", "&"),
        ] {
            assert_eq!(decoded(text), shown, "{text}");
        }
    }

    #[test]
    fn anything_else_is_not_read() {
        for html in [
            "<h1>a</h1>",
            "<script>alert(1)</script>",
            "<details><summary>a</summary></details>",
            "<!-- a -->",
            "<p>a<!-- b --></p>",
            "<!DOCTYPE html>",
            "<?php ?>",
            "<div align=\"center\">",
            "</div>",
            "<p>a",
            "<p><b>a</p></b>",
            "<strong>a</b>",
            "<p><p>a</p></p>",
            "<p><div>a</div></p>",
            "<b><p>a</p></b>",
            "<a href=a><b><a href=b>a</a></b></a>",
            "<p/>",
            "</br>",
            "<p",
            "<p align",
            "<p align=",
            "<p align=\"center>a</p>",
            "<img src=\"a\"alt=\"b\">",
            "<p =a>b</p>",
            "<p>a</p b>",
            "</",
        ] {
            assert_eq!(read(html), None, "{html}");
        }
    }

    #[test]
    fn the_start_of_our_readme_is_read() {
        // A checkout on Windows may have either line ending.
        let readme = include_str!("../../README.md").replace("\r\n", "\n");
        let start = &readme[..readme
            .find("Neruvik is a native desktop IDE")
            .expect("the intro")];
        for ending in ["\n", "\r\n"] {
            let blocks: Vec<_> = start
                .split("\n\n")
                .filter(|block| !block.trim().is_empty())
                .map(|block| block.replace('\n', ending))
                .map(|block| rich::read(&block).unwrap_or_else(|| panic!("{block:?}")))
                .collect();
            assert_eq!(blocks.len(), 5);
            let centered = |block: &Vec<Paragraph>| block.iter().all(|p| p.align == Align::Center);
            assert!(blocks.iter().all(centered));
            let links = |block: &[Paragraph]| {
                let items = block.iter().flat_map(|paragraph| &paragraph.items);
                items.filter(|item| item.link.is_some()).count()
            };
            assert_eq!(
                blocks.iter().map(|b| links(b)).collect::<Vec<_>>(),
                [0, 0, 4, 4, 0]
            );
        }
    }
}
