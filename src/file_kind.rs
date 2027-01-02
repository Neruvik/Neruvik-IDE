//! What kind of file a path is, for the icon beside it in the project tree.
//!
//! Source code shares one color and is told apart by a short mark inside the file
//! outline, so the list of supported languages can grow without running out of colors.

use std::path::Path;

use egui::{Color32, FontId, Pos2, Rect, Shape, Stroke, Ui, vec2};

use crate::theme::pal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Rust,
    Go,
    Php,
    TypeScript,
    Tsx,
    JavaScript,
    Jsx,
    Html,
    Css,
    Scss,
    Vue,
    Svelte,
    Json,
    Toml,
    Lock,
    Markdown,
    Http,
    Image,
    Text,
    Other,
}

impl FileKind {
    pub fn of(path: &Path) -> Self {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        match extension.as_deref() {
            Some("rs") => Self::Rust,
            Some("go") => Self::Go,
            Some("php") => Self::Php,
            Some("ts" | "mts" | "cts") => Self::TypeScript,
            Some("tsx") => Self::Tsx,
            Some("js" | "mjs" | "cjs") => Self::JavaScript,
            Some("jsx") => Self::Jsx,
            Some("html" | "htm") => Self::Html,
            Some("css") => Self::Css,
            Some("scss") => Self::Scss,
            Some("vue") => Self::Vue,
            Some("svelte") => Self::Svelte,
            Some("json") => Self::Json,
            Some("toml") => Self::Toml,
            Some("lock") => Self::Lock,
            Some("md" | "markdown") => Self::Markdown,
            Some("http") => Self::Http,
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp") => Self::Image,
            Some("txt" | "log") => Self::Text,
            _ => Self::Other,
        }
    }

    /// Every language shares the blue, so a new one needs no new color.
    pub fn color(self) -> Color32 {
        let palette = pal();
        match self {
            Self::Rust
            | Self::Go
            | Self::Php
            | Self::TypeScript
            | Self::Tsx
            | Self::JavaScript
            | Self::Jsx
            | Self::Html
            | Self::Css
            | Self::Scss
            | Self::Vue
            | Self::Svelte => palette.blue,
            Self::Json | Self::Toml => palette.amber,
            Self::Markdown | Self::Http => palette.green,
            Self::Image => palette.purple,
            Self::Lock | Self::Text | Self::Other => palette.muted,
        }
    }
}

/// The width the icon of a file has in a row, so the names line up whatever the icon is.
pub const SLOT: f32 = 36.0;
/// Where the icon's middle is, from the left edge of the file's row content. Left of a
/// folder's icon, so a tag's longer text reaches out toward the arrow, not into the name.
pub const ICON_CENTER: f32 = 9.0;

impl FileKind {
    /// The text the icon is made of, such as `<rs>`: source code and Markdown. The other
    /// files are drawn as an outline, with a mark inside it where the kind has one.
    pub fn tag(self) -> Option<&'static str> {
        match self {
            Self::Rust => Some("<rs>"),
            Self::Go => Some("<go>"),
            Self::Php => Some("<php>"),
            Self::TypeScript => Some("<ts>"),
            Self::Tsx => Some("<tsx>"),
            Self::JavaScript => Some("<js>"),
            Self::Jsx => Some("<jsx>"),
            Self::Html => Some("<html>"),
            Self::Css => Some("<css>"),
            Self::Scss => Some("<scss>"),
            Self::Vue => Some("<vue>"),
            Self::Svelte => Some("<sv>"),
            Self::Markdown => Some("M↓"),
            Self::Json
            | Self::Toml
            | Self::Lock
            | Self::Http
            | Self::Image
            | Self::Text
            | Self::Other => None,
        }
    }

    /// The mark inside the outline of a file that has no tag.
    fn mark(self) -> &'static str {
        match self {
            Self::Json => "{}",
            Self::Toml => "TM",
            Self::Lock => "LK",
            Self::Http => "»",
            Self::Image => "IM",
            Self::Text => "≡",
            _ => "",
        }
    }
}

/// How wide a letter of a monospaced face is, for a font of one point.
const MONOSPACE_WIDTH: f32 = 0.6;

/// The largest font in which `text` fits the icon slot, in a monospaced face.
fn tag_font_size(text: &str) -> f32 {
    let fitting = (SLOT - 2.0) / (text.chars().count() as f32 * MONOSPACE_WIDTH);
    fitting.min(11.5)
}

impl FileKind {
    /// The width of the icon itself, for a place where names do not have to line up.
    pub fn width(self) -> f32 {
        self.tag().map_or(16.0, |tag| {
            tag.chars().count() as f32 * MONOSPACE_WIDTH * tag_font_size(tag)
        })
    }
}

/// Draw the icon of `kind` centered on `center`: its tag, or an outline for a file of
/// no known kind.
pub fn paint(ui: &Ui, center: Pos2, kind: FileKind, tint: f32) {
    let color = kind.color().gamma_multiply(tint);
    let Some(tag) = kind.tag() else {
        paint_outline(ui, center, vec2(11.0, 14.0), color, kind.mark());
        return;
    };
    // The fonts have no bold: a second pass a third of a point aside thickens the strokes.
    for shift in [-0.35, 0.35] {
        ui.painter().text(
            Pos2::new(center.x + shift, center.y),
            egui::Align2::CENTER_CENTER,
            tag,
            FontId::monospace(tag_font_size(tag)),
            color,
        );
    }
}

/// A file outline of any size, with `mark` in it when there is one.
pub fn paint_outline(ui: &Ui, center: Pos2, size: egui::Vec2, color: Color32, mark: &str) {
    let rect = Rect::from_center_size(center, size);
    let scale = size.x / 11.0;
    let fold = 3.5 * scale;
    let outline = vec![
        rect.left_top(),
        Pos2::new(rect.right() - fold, rect.top()),
        Pos2::new(rect.right(), rect.top() + fold),
        rect.right_bottom(),
        rect.left_bottom(),
        rect.left_top(),
    ];
    let painter = ui.painter();
    painter.add(Shape::line(
        outline,
        Stroke::new(1.2_f32 * scale.sqrt(), color),
    ));
    painter.add(Shape::line(
        vec![
            Pos2::new(rect.right() - fold, rect.top()),
            Pos2::new(rect.right() - fold, rect.top() + fold),
            Pos2::new(rect.right(), rect.top() + fold),
        ],
        Stroke::new(scale.sqrt(), color),
    ));
    if !mark.is_empty() {
        painter.text(
            Pos2::new(center.x, center.y + 2.0 * scale),
            egui::Align2::CENTER_CENTER,
            mark,
            FontId::proportional(6.5 * scale),
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_languages_share_a_color_and_differ_by_tag() {
        let kinds = [
            "a.rs", "a.go", "a.php", "a.ts", "a.tsx", "a.js", "a.jsx", "a.html", "a.css", "a.scss",
            "a.vue", "a.svelte",
        ]
        .map(|name| FileKind::of(Path::new(name)));
        let color = kinds[0].color();
        assert!(kinds.iter().all(|kind| kind.color() == color));
        let mut tags: Vec<_> = kinds.iter().filter_map(|kind| kind.tag()).collect();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), kinds.len(), "every language needs its own tag");
    }

    #[test]
    fn only_code_and_markdown_have_a_tag_and_every_tag_fits_the_slot() {
        let tagged = [
            "a.rs", "a.go", "a.php", "a.ts", "a.tsx", "a.js", "a.jsx", "a.html", "a.css", "a.scss",
            "a.vue", "a.svelte", "a.md",
        ];
        for name in tagged {
            let tag = FileKind::of(Path::new(name))
                .tag()
                .unwrap_or_else(|| panic!("{name} has no tag"));
            let width = tag.chars().count() as f32 * 0.6 * tag_font_size(tag);
            assert!(width <= SLOT, "{tag} is {width} wide in a slot of {SLOT}");
            assert!(
                tag_font_size(tag) >= 8.0,
                "{tag} would be too small to read"
            );
        }
        for name in [
            "a.json", "a.toml", "a.lock", "a.http", "a.png", "a.txt", "LICENSE",
        ] {
            assert_eq!(FileKind::of(Path::new(name)).tag(), None, "{name}");
        }
        assert_eq!(FileKind::Json.mark(), "{}");
        assert_eq!(FileKind::Other.mark(), "");
    }

    #[test]
    fn kind_follows_the_extension_not_its_case() {
        assert_eq!(FileKind::of(Path::new("src/MAIN.RS")), FileKind::Rust);
        assert_eq!(FileKind::of(Path::new("a.mts")), FileKind::TypeScript);
        assert_eq!(FileKind::of(Path::new("README.md")), FileKind::Markdown);
        assert_eq!(FileKind::of(Path::new("requests.http")), FileKind::Http);
        assert_eq!(FileKind::of(Path::new("LICENSE")), FileKind::Other);
    }

    #[test]
    fn lock_files_are_found_by_their_name() {
        assert_eq!(FileKind::of(Path::new("Cargo.lock")), FileKind::Lock);
        assert_eq!(FileKind::of(Path::new("yarn.lock")), FileKind::Lock);
    }

    #[test]
    fn markdown_carries_an_m_and_a_down_arrow_in_green() {
        assert_eq!(FileKind::Markdown.tag(), Some("M↓"));
        assert_eq!(FileKind::Markdown.color(), pal().green);
    }
}
