//! Documentation from language servers, in hover replies and on suggestions: what kind each
//! piece is and how it is drawn. Drawing it fetches nothing and opens only web links.

use egui::{OutputCommand, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// Markdown with its images already replaced by their alt text.
    Markdown(String),
    /// Text shown as it is.
    Plain(String),
}

/// The pieces of a hover reply's `contents`: `MarkupContent`, `MarkedString` or a list of
/// the latter.
pub(crate) fn hover_parts(contents: &Value) -> Vec<Part> {
    contents
        .as_array()
        .map_or_else(|| std::slice::from_ref(contents), Vec::as_slice)
        .iter()
        .filter_map(|content| match content.as_str() {
            Some(text) => markdown(text),
            None => marked(content),
        })
        .collect()
}

/// The `documentation` of a suggestion, where a bare string is plain text.
pub(crate) fn item_documentation(documentation: &Value) -> Option<Part> {
    match documentation.as_str() {
        Some(text) => plain(text),
        None => marked(documentation),
    }
}

/// An object with a `value`: `MarkupContent` with a `kind`, or code with its `language`.
fn marked(content: &Value) -> Option<Part> {
    let value = content["value"].as_str()?;
    if let Some(language) = content["language"].as_str() {
        // Checked like any markdown: an odd `language` leaves the code outside the fence.
        return (!value.is_empty())
            .then(|| markdown(&code_block(language, value)))
            .flatten();
    }
    if content["kind"] == "plaintext" {
        plain(value)
    } else {
        markdown(value)
    }
}

fn plain(text: &str) -> Option<Part> {
    (!text.trim().is_empty()).then(|| Part::Plain(text.to_owned()))
}

/// `text` as Markdown to draw; none if there is nothing in it to show.
pub(crate) fn markdown(text: &str) -> Option<Part> {
    // Checked afterwards: an image without alt text leaves nothing to show.
    let stripped = without_images(text);
    // Removing an image can join what was around it into another one. Only crafted text
    // does that, so it is shown as it is.
    if has_image(&stripped) {
        return plain(text);
    }
    (!stripped.trim().is_empty()).then_some(Part::Markdown(stripped))
}

/// A fenced block whose fence is longer than any run of backticks inside.
fn code_block(language: &str, code: &str) -> String {
    let longest = code
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{language}\n{code}\n{fence}")
}

/// The extensions the viewer reads with, so that both find the same elements.
pub(crate) fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_DEFINITION_LIST
}

fn has_image(markdown: &str) -> bool {
    Parser::new_ext(markdown, options())
        .any(|event| matches!(event, Event::Start(Tag::Image { .. })))
}

/// Replaces each image with its alt text, so no address reaches an image loader.
fn without_images(markdown: &str) -> String {
    let mut result = String::with_capacity(markdown.len());
    let mut copied = 0;
    let mut depth = 0_usize;
    let mut alt = String::new();
    for (event, range) in Parser::new_ext(markdown, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Image { .. }) => {
                if depth == 0 {
                    result.push_str(&markdown[copied..range.start]);
                    copied = range.end;
                }
                depth += 1;
            }
            Event::End(TagEnd::Image) => {
                depth -= 1;
                if depth == 0 {
                    // Escaped, so that the text cannot form markdown, such as an image.
                    for c in alt.drain(..) {
                        if c.is_ascii_punctuation() {
                            result.push('\\');
                        }
                        result.push(c);
                    }
                }
            }
            Event::Text(text) | Event::Code(text) if depth > 0 => alt.push_str(&text),
            Event::SoftBreak | Event::HardBreak if depth > 0 => alt.push(' '),
            _ => {}
        }
    }
    result.push_str(&markdown[copied..]);
    result
}

fn is_web(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    url.starts_with("http://") || url.starts_with("https://")
}

/// Draws the pieces one below another, with selectable text. Only links to web pages open.
pub(crate) fn show(ui: &mut Ui, cache: &mut CommonMarkCache, parts: &[Part]) {
    with_web_links(ui, |ui| {
        for (index, part) in parts.iter().enumerate() {
            ui.push_id(index, |ui| part.draw(ui, cache, CommonMarkViewer::new()));
        }
    });
}

impl Part {
    /// Draws the piece. The addresses of its links are up to [`with_web_links`].
    pub(crate) fn draw(
        &self,
        ui: &mut Ui,
        cache: &mut CommonMarkCache,
        viewer: CommonMarkViewer<'_>,
    ) {
        match self {
            Self::Markdown(text) => {
                viewer.show(ui, cache, text);
            }
            Self::Plain(text) => {
                ui.add(egui::Label::new(text).selectable(true).wrap());
            }
        }
    }
}

/// Of the links clicked in what `draw` draws, opens only those to web pages; the other
/// addresses are returned.
pub(crate) fn with_web_links(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) -> Vec<String> {
    let before = ui.ctx().output(|output| output.commands.len());
    draw(ui);
    // The viewer's links open any address a server wrote; only web pages may open.
    let mut others = Vec::new();
    ui.ctx().output_mut(|output| {
        let mut index = 0;
        output.commands.retain(|command| {
            let drawn_here = index >= before;
            index += 1;
            match command {
                OutputCommand::OpenUrl(open) if drawn_here && !is_web(&open.url) => {
                    others.push(open.url.clone());
                    false
                }
                _ => true,
            }
        });
    });
    others
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use serde_json::json;

    #[test]
    fn the_shapes_of_a_hover_reply() {
        let markdown = |text: &str| Part::Markdown(text.to_owned());
        assert_eq!(
            hover_parts(&json!({"kind": "markdown", "value": "### a"})),
            [markdown("### a")]
        );
        assert_eq!(
            hover_parts(&json!({"kind": "plaintext", "value": "**a**"})),
            [Part::Plain("**a**".into())]
        );
        assert_eq!(
            hover_parts(&json!(["# a", {"language": "php", "value": "$a;"}, ""])),
            [markdown("# a"), markdown("```php\n$a;\n```")]
        );
        assert_eq!(
            hover_parts(&json!({"language": "md", "value": "```"})),
            [markdown("````md\n```\n````")]
        );
        assert_eq!(hover_parts(&json!("")), []);
        assert_eq!(hover_parts(&json!("![](x.png)")), []);
        assert_eq!(hover_parts(&Value::Null), []);
    }

    #[test]
    fn the_shapes_of_item_documentation() {
        assert_eq!(
            item_documentation(&json!("*a*")),
            Some(Part::Plain("*a*".into()))
        );
        assert_eq!(
            item_documentation(&json!({"kind": "markdown", "value": "*a*"})),
            Some(Part::Markdown("*a*".into()))
        );
        assert_eq!(item_documentation(&Value::Null), None);
    }

    #[test]
    fn images_become_their_alt_text() {
        for (markdown, expected) in [
            ("a ![logo](https://x/a.png) b", "a logo b"),
            ("![](file:///etc/passwd)", ""),
            (
                "[![build](https://x/b.svg)](https://x)",
                "[build](https://x)",
            ),
            (
                "![a][r]\n\n[r]: https://x/a.png",
                "a\n\n[r]: https://x/a.png",
            ),
            ("|a|\n|-|\n|![in table](x)|", "|a|\n|-|\n|in table|"),
            ("![![deep](x)](y)", "deep"),
            (r"![!\[n](x)](y)", r"\!\[n](y)"),
            ("`![code](x)`", "`![code](x)`"),
            ("![two\nlines](x)", "two lines"),
        ] {
            assert_eq!(without_images(markdown), expected, "{markdown}");
        }
        let escaped = without_images(r"![\!\[a\](x)](y)");
        assert!(!has_image(&escaped), "{escaped}");
    }

    #[test]
    fn no_image_survives_in_what_is_drawn_as_markdown() {
        for contents in [
            // Removing the first image joins `!` to the link after it.
            json!("!![](x)[n](file:///etc/passwd)"),
            json!("!!![](x)[](y)[n](file:///etc/passwd)"),
            json!("![a]![](x)(file:///etc/passwd)"),
            // A language that breaks the fence leaves the code outside it.
            json!({"language": "a`", "value": "![n](file:///etc/passwd)"}),
            json!({"language": "a\n```", "value": "![n](file:///etc/passwd)"}),
        ] {
            for part in hover_parts(&contents) {
                if let Part::Markdown(text) = part {
                    assert!(!has_image(&text), "{contents}: {text}");
                }
            }
        }
    }

    /// Clicks the first link of `markdown` and returns the addresses asked to open.
    fn clicked(markdown: &str) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let parts = [Part::Markdown(markdown.to_owned())];
        let at = egui::pos2(12.0, 8.0);
        let mut opened = Vec::new();
        let frames = [
            vec![],
            vec![egui::Event::PointerMoved(at)],
            vec![press(at, true)],
            vec![press(at, false)],
        ];
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 300.0),
                )),
                events,
                ..Default::default()
            };
            let output = ctx.run_ui_quiet(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| show(ui, &mut cache, &parts));
            });
            opened.extend(
                output
                    .platform_output
                    .commands
                    .into_iter()
                    .filter_map(|command| match command {
                        OutputCommand::OpenUrl(open) => Some(open.url),
                        _ => None,
                    }),
            );
        }
        opened
    }

    fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn only_web_links_open() {
        assert_eq!(
            clicked("[documentation](https://example.com)"),
            ["https://example.com"]
        );
        for link in [
            "[documentation](file:///etc/passwd)",
            "[documentation](javascript:alert(1))",
            "[documentation](mailto:a@example.com)",
        ] {
            assert_eq!(clicked(link), [""; 0], "{link}");
        }
    }
}
