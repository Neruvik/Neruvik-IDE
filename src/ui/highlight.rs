//! Incremental syntax coloring with a cached laid-out galley.

use crate::{
    Color32, FontId, LayoutJob, LinesWithEndings, SyntaxSet, TextFormat, pal, theme::Palette,
};
use eframe::egui::{self, text::Galley};
use std::{ops::Range, sync::Arc};
use syntect::{
    highlighting::{HighlightState, Highlighter, RangedHighlightIterator, Theme},
    parsing::{ParseState, Scope, ScopeStack, SyntaxReference},
};

/// What the colors are computed from.
pub(crate) struct Source<'a> {
    pub(crate) syntax: &'a SyntaxReference,
    pub(crate) syntax_set: &'a SyntaxSet,
    pub(crate) theme: &'a Theme,
    pub(crate) font: &'a FontId,
    pub(crate) row_height: f32,
    /// Display offsets where the layout leaves a gap of this width before the character,
    /// for the marker of a folded block that keeps its closing bracket on the line.
    pub(crate) gaps: &'a [(usize, f32)],
    /// The width where a line wraps; infinite to keep each line on one row.
    pub(crate) wrap: f32,
}

/// The syntect state at a line boundary.
#[derive(Clone, PartialEq)]
struct Snapshot {
    parse: ParseState,
    color: HighlightState,
    /// The scopes open at the boundary, to tell strings and comments from code.
    scopes: ScopeStack,
    /// The boundary is inside a comment that opened with `/**`.
    doc: bool,
}

struct Line {
    text: String,
    before: Snapshot,
    parts: Vec<(Range<usize>, Color32)>,
    runs: Vec<MapRun>,
    /// Byte ranges of the line inside a string or a comment.
    inert: Vec<Range<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MapRun {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) color: Color32,
}

#[derive(Default)]
pub(crate) struct Highlight {
    job: LayoutJob,
    pub(super) rows: Vec<Vec<MapRun>>,
    lines: Vec<Line>,
    end: Option<Snapshot>,
    font: FontId,
    row_height: f32,
    gaps: Vec<(usize, f32)>,
    wrap: f32,
    /// Character ranges of the text inside a string or a comment, in order.
    inert: Vec<Range<usize>>,
    /// Counts the times the text was colored again, to tell when `bracket` is stale.
    revision: u64,
    /// The last pair found, for the caret and the revision it was found at.
    bracket: Option<(usize, u64, Option<crate::brackets::Pair>)>,
    /// The id of the palette the colors are from.
    palette: &'static str,
    laid_out: Option<LaidOut>,
}

/// The last layout, and what tells that it can still be drawn.
struct LaidOut {
    galley: Arc<Galley>,
    scale: f32,
    probe: Arc<Galley>,
}

/// A layout that egui keeps for as long as its font atlas. A galley points at its glyphs in
/// the atlas, which egui starts over when it fills up or when the theme switches between
/// dark and light. It then forgets its own layouts, so another probe means another atlas.
/// Asked for on every frame, or egui forgets it for not being used.
fn atlas_probe(ui: &egui::Ui) -> Arc<Galley> {
    ui.fonts_mut(|fonts| {
        fonts.layout_no_wrap(
            "x".to_owned(),
            FontId::monospace(12.0),
            Color32::PLACEHOLDER,
        )
    })
}

impl Highlight {
    /// The laid-out text, reusing the last layout while nothing changed.
    pub(crate) fn galley(&mut self, ui: &egui::Ui, text: &str, source: &Source<'_>) -> Arc<Galley> {
        self.update_if_changed(text, source);
        let scale = ui.ctx().pixels_per_point();
        let probe = atlas_probe(ui);
        if let Some(last) = &self.laid_out
            && last.scale.to_bits() == scale.to_bits()
            && Arc::ptr_eq(&last.probe, &probe)
        {
            return Arc::clone(&last.galley);
        }
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(self.job.clone()));
        self.laid_out = Some(LaidOut {
            galley: Arc::clone(&galley),
            scale,
            probe,
        });
        galley
    }

    /// Colors the text again only when it differs from what was colored last.
    fn update_if_changed(&mut self, text: &str, source: &Source<'_>) {
        self.update_in(text, source, pal());
    }

    fn update_in(&mut self, text: &str, source: &Source<'_>, palette: &'static Palette) {
        if self.palette != palette.id {
            // No line keeps its colors.
            self.palette = palette.id;
            self.lines.clear();
            self.end = None;
            self.update(text, source, palette);
        } else if self.job.text != text
            || self.font != *source.font
            || self.row_height.to_bits() != source.row_height.to_bits()
            || self.gaps != source.gaps
        {
            self.update(text, source, palette);
        } else if self.wrap.to_bits() != source.wrap.to_bits() {
            // Only the layout changes, as while a window is resized: the colored pieces stay.
            self.wrap = source.wrap;
            self.job.wrap.max_width = source.wrap;
            self.laid_out = None;
        }
    }

    /// Re-colors from the first changed line until the parser state matches
    /// the one stored before the same (unchanged) line.
    fn update(&mut self, text: &str, source: &Source<'_>, palette: &Palette) {
        self.laid_out = None;
        self.revision += 1;
        let new_lines: Vec<&str> = LinesWithEndings::from(text).collect();
        let old = std::mem::take(&mut self.lines);
        let (old_len, new_len) = (old.len(), new_lines.len());
        let shared = old_len.min(new_len);
        let prefix = old
            .iter()
            .zip(&new_lines)
            .take_while(|(old, new)| old.text == **new)
            .count();
        let suffix = old
            .iter()
            .rev()
            .zip(new_lines.iter().rev())
            .take(shared - prefix)
            .take_while(|(old, new)| old.text == **new)
            .count();
        let highlighter = Highlighter::new(source.theme);
        let mut head = old;
        let mut tail = head.split_off(prefix);
        let mut state = tail
            .first()
            .map(|line| line.before.clone())
            .or_else(|| self.end.clone())
            .unwrap_or_else(|| Snapshot {
                parse: ParseState::new(source.syntax),
                color: HighlightState::new(&highlighter, ScopeStack::new()),
                scopes: ScopeStack::new(),
                doc: false,
            });
        let mut converged = false;
        for (index, text) in new_lines.iter().enumerate().skip(prefix) {
            if index + suffix >= new_len {
                let old_index = index + old_len - new_len;
                if tail[old_index - prefix].before == state {
                    head.extend(tail.drain(old_index - prefix..));
                    converged = true;
                    break;
                }
            }
            let before = state.clone();
            head.push(color_line(
                text,
                before,
                &mut state,
                &highlighter,
                (source, palette),
            ));
        }
        if !converged {
            self.end = Some(state);
        }
        self.lines = head;
        self.rebuild(source);
    }

    /// The bracket pair at `caret` in the text that was colored last, found again only
    /// when the caret or the text moved.
    pub(crate) fn bracket_pair(&mut self, caret: usize) -> Option<crate::brackets::Pair> {
        if let Some((at, revision, pair)) = self.bracket
            && at == caret
            && revision == self.revision
        {
            return pair;
        }
        let pair = crate::brackets::pair(&self.job.text, caret, &self.inert);
        self.bracket = Some((caret, self.revision, pair));
        pair
    }

    /// Check the cached syntax scopes for a character in the current display text.
    pub(crate) fn in_comment_or_string(&self, displayed: &str, offset: usize) -> bool {
        let index = self.inert.partition_point(|range| range.end <= offset);
        self.inert
            .get(index)
            .is_some_and(|range| range.contains(&offset) && self.job.text == displayed)
    }

    fn rebuild(&mut self, source: &Source<'_>) {
        self.job = LayoutJob {
            first_row_min_height: source.row_height,
            wrap: egui::text::TextWrapping {
                max_width: source.wrap,
                ..Default::default()
            },
            ..Default::default()
        };
        self.font = source.font.clone();
        self.row_height = source.row_height;
        self.gaps = source.gaps.to_vec();
        self.wrap = source.wrap;
        self.rows.clear();
        self.inert.clear();
        // The gaps are ordered by offset, like the pieces: walk both together.
        let mut gaps = source.gaps.iter().peekable();
        let mut offset = 0;
        for line in &self.lines {
            for range in &line.inert {
                let start = offset + line.text[..range.start].chars().count();
                let end = start + line.text[range.clone()].chars().count();
                match self.inert.last_mut() {
                    Some(last) if last.end == start => last.end = end,
                    _ => self.inert.push(start..end),
                }
            }
            for (range, color) in &line.parts {
                let piece = &line.text[range.clone()];
                let format = TextFormat {
                    font_id: source.font.clone(),
                    line_height: Some(source.row_height),
                    color: *color,
                    ..Default::default()
                };
                let length = piece.chars().count();
                let (mut from, mut space) = (0, 0.0);
                while let Some(&(at, width)) = gaps.next_if(|(at, _)| *at < offset + length) {
                    let Some(at) = at.checked_sub(offset) else {
                        continue;
                    };
                    let split = piece
                        .char_indices()
                        .nth(at)
                        .map_or(piece.len(), |(byte, _)| byte);
                    self.job.append(&piece[from..split], space, format.clone());
                    (from, space) = (split, width);
                }
                self.job.append(&piece[from..], space, format);
                offset += length;
            }
            self.rows.push(line.runs.clone());
        }
    }
}

/// Colors one line and advances `state` past it.
fn color_line(
    text: &str,
    before: Snapshot,
    state: &mut Snapshot,
    highlighter: &Highlighter<'_>,
    (source, palette): (&Source<'_>, &Palette),
) -> Line {
    let mut inert = Vec::new();
    let colored = match state.parse.parse_line(text, source.syntax_set) {
        Ok(ops) => {
            let zones = zones(text, &ops, &mut state.scopes, &mut state.doc);
            inert = zones.inert;
            let colored = RangedHighlightIterator::new(&mut state.color, &ops, text, highlighter)
                .map(|(style, _, range)| (range, syntax_color(style.foreground, palette)))
                .collect::<Vec<_>>();
            // The PHP grammar sees a doc comment only when its first line ends at `/**`.
            if source.syntax.name == "PHP" {
                color_tags(colored, &tags(text, &zones.doc), (highlighter, palette))
            } else {
                colored
            }
        }
        Err(_) => vec![(0..text.len(), palette.muted)],
    };
    let mut runs = Vec::new();
    let mut column = 0;
    for (range, color) in &colored {
        let part = &text[range.clone()];
        if column < 112 && !part.trim().is_empty() {
            let lead = part.chars().take_while(|c| c.is_whitespace()).count();
            runs.push(MapRun {
                start: column + lead,
                end: column + part.trim_end().chars().count(),
                color: *color,
            });
        }
        column += part.chars().count();
    }
    Line {
        text: text.to_owned(),
        before,
        parts: colored,
        runs,
        inert,
    }
}

/// Where a line is not code.
#[derive(Default)]
struct Zones {
    /// Byte ranges inside a string or a comment.
    inert: Vec<Range<usize>>,
    /// Byte ranges inside a comment that opened with `/**`.
    doc: Vec<Range<usize>>,
}

/// Follows the scopes the parser opens and closes along the line. `doc` carries over
/// whether the comment open at the start of the line is a doc comment.
fn zones(
    text: &str,
    ops: &[(usize, syntect::parsing::ScopeStackOp)],
    scopes: &mut ScopeStack,
    doc: &mut bool,
) -> Zones {
    let mut zones = Zones::default();
    let (Ok(string), Ok(comment)) = (Scope::new("string"), Scope::new("comment")) else {
        return zones;
    };
    let within = |scopes: &ScopeStack, outer: Scope| {
        scopes
            .as_slice()
            .iter()
            .any(|scope| outer.is_prefix_of(*scope))
    };
    let mut position = 0;
    for (at, op) in ops {
        let at = (*at).min(text.len());
        let commented = within(scopes, comment);
        if commented || within(scopes, string) {
            extend(&mut zones.inert, position..at);
        }
        if commented && *doc {
            extend(&mut zones.doc, position..at);
        }
        position = at;
        if scopes.apply(op).is_err() {
            break;
        }
        match (commented, within(scopes, comment)) {
            (false, true) => {
                let opener = &text[at..];
                *doc = opener.starts_with("/**") && !opener.starts_with("/**/");
            }
            (true, false) => *doc = false,
            _ => {}
        }
    }
    let commented = within(scopes, comment);
    if commented || within(scopes, string) {
        extend(&mut zones.inert, position..text.len());
    }
    if commented && *doc {
        extend(&mut zones.doc, position..text.len());
    }
    zones
}

fn extend(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    match ranges.last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => ranges.push(range),
    }
}

/// The `@tag` words of the doc comment ranges of a line.
fn tags(text: &str, doc: &[Range<usize>]) -> Vec<Range<usize>> {
    let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '\\');
    doc.iter()
        .flat_map(|range| {
            text[range.clone()]
                .match_indices('@')
                .map(move |(at, _)| range.start + at)
        })
        .filter(|&at| {
            let opens = text[..at]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || matches!(c, '*' | '{'));
            opens && text[at + 1..].starts_with(|c: char| c.is_ascii_alphabetic())
        })
        .map(|at| {
            let rest = &text[at + 1..];
            let length = rest.find(|c| !name(c)).unwrap_or(rest.len());
            at..at + 1 + length
        })
        .collect()
}

/// The theme's color of a tag in a doc block.
fn tag_color(highlighter: &Highlighter<'_>, palette: &Palette) -> Color32 {
    let stack: Vec<Scope> = [
        "source.php",
        "comment.block.documentation.phpdoc.php",
        "keyword.other.phpdoc.php",
    ]
    .into_iter()
    .filter_map(|scope| Scope::new(scope).ok())
    .collect();
    syntax_color(highlighter.style_for_stack(&stack).foreground, palette)
}

/// Splits the colored pieces so that each tag has the theme's color for one.
fn color_tags(
    parts: Vec<(Range<usize>, Color32)>,
    tags: &[Range<usize>],
    (highlighter, palette): (&Highlighter<'_>, &Palette),
) -> Vec<(Range<usize>, Color32)> {
    if tags.is_empty() {
        return parts;
    }
    let color = tag_color(highlighter, palette);
    let mut split = Vec::with_capacity(parts.len() + tags.len() * 2);
    for (part, base) in parts {
        let mut from = part.start;
        for tag in tags {
            let inside = tag.start.max(from)..tag.end.min(part.end);
            if inside.is_empty() {
                continue;
            }
            if from < inside.start {
                split.push((from..inside.start, base));
            }
            from = inside.end;
            split.push((inside, color));
        }
        if from < part.end {
            split.push((from..part.end, base));
        }
    }
    split
}

/// The lines of `text` colored by the grammar of `syntax`, one laid-out line each with no line
/// ending, the first token of each set in by `indent`. For text that is read, not edited: the
/// whole text is colored at once, so it is meant for a few hundred kilobytes.
pub(crate) fn colored_lines(
    text: &str,
    (syntax, set, theme): (&SyntaxReference, &SyntaxSet, &Theme),
    (size, indent): (f32, f32),
) -> Vec<LayoutJob> {
    let palette = pal();
    let mut highlighter = syntect::easy::HighlightLines::new(syntax, theme);
    LinesWithEndings::from(text)
        .map(|line| {
            let mut job = LayoutJob::default();
            let mut indent = indent;
            let tokens = highlighter
                .highlight_line(line, set)
                .unwrap_or_else(|_| vec![(syntect::highlighting::Style::default(), line)]);
            for (style, token) in tokens {
                let token = token.trim_end_matches(['\n', '\r']);
                if token.is_empty() {
                    continue;
                }
                job.append(
                    token,
                    std::mem::take(&mut indent),
                    TextFormat {
                        font_id: FontId::monospace(size),
                        color: syntax_color(style.foreground, palette),
                        ..TextFormat::default()
                    },
                );
            }
            job
        })
        .collect()
}

/// The whole `text` laid out as one piece, colored like [`colored_lines`].
pub(crate) fn colored_text(
    text: &str,
    grammar: (&SyntaxReference, &SyntaxSet, &Theme),
    size: f32,
) -> LayoutJob {
    let mut whole = LayoutJob::default();
    for (index, line) in colored_lines(text, grammar, (size, 0.0)).iter().enumerate() {
        if index > 0 {
            whole.append(
                "\n",
                0.0,
                TextFormat::simple(FontId::monospace(size), pal().ink),
            );
        }
        for section in &line.sections {
            let range = section.byte_range.start.0..section.byte_range.end.0;
            whole.append(&line.text[range], 0.0, section.format.clone());
        }
    }
    whole
}

fn syntax_color(color: syntect::highlighting::Color, palette: &Palette) -> Color32 {
    // Adjust only editor tokens, keeping the shared UI accents unchanged.
    let readable = |token: Color32| match palette.id {
        "darcula" => token.lerp_to_gamma(palette.ink, 0.45),
        "light" => token.lerp_to_gamma(palette.ink, 0.35),
        _ => token,
    };
    match (color.r, color.g, color.b) {
        (180, 142, 173) | (208, 135, 112) => readable(palette.amber),
        (191, 97, 106) => readable(palette.purple),
        (163, 190, 140) => readable(palette.green),
        (143, 161, 179) | (235, 203, 139) => palette.blue,
        (101, 115, 126) => readable(palette.comment),
        (192, 197, 206) if palette.is_light() => palette.ink.lerp_to_gamma(palette.muted, 0.4),
        _ => legible(
            Color32::from_rgb(color.r, color.g, color.b),
            palette.is_light(),
            palette.muted,
        ),
    }
}

/// The syntax theme is made for a dark background: its pale colors, such as the ones of
/// brackets and punctuation, vanish on a light one. Pull them toward `soft`, a muted dark.
fn legible(color: Color32, light: bool, soft: Color32) -> Color32 {
    if !light {
        return color;
    }
    let luma = 0.2126 * f32::from(color.r())
        + 0.7152 * f32::from(color.g())
        + 0.0722 * f32::from(color.b());
    if luma <= 120.0 {
        return color;
    }
    let pull = 0.6 + 0.4 * ((luma - 120.0) / 135.0).clamp(0.0, 1.0);
    color.lerp_to_gamma(soft, pull)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    #[test]
    fn pale_syntax_colors_are_darkened_only_on_light_palettes() {
        let soft = Color32::from_rgb(95, 103, 120);
        let pale = Color32::from_rgb(223, 225, 230);
        assert_eq!(legible(pale, false, soft), pale);
        let darkened = legible(pale, true, soft);
        assert!(darkened.r() < 125 && darkened.g() < 125 && darkened.b() < 135);
        let dark = Color32::from_rgb(30, 110, 180);
        assert_eq!(legible(dark, true, soft), dark);
    }
    use syntect::highlighting::ThemeSet;

    #[test]
    fn syntax_tokens_stay_readable_on_editor_backgrounds() {
        let syntaxes = SyntaxSet::load_defaults_newlines();
        let themes = ThemeSet::load_defaults();
        let theme = &themes.themes["base16-ocean.dark"];
        for (extension, keyword, line) in [
            ("rs", "fn", r#"fn greet() { "hello" } // note"#),
            ("py", "def", r#"def greet(): return "hello" # note"#),
            (
                "js",
                "function",
                r#"function greet() { return "hello" } // note"#,
            ),
        ] {
            let syntax = syntaxes
                .find_syntax_by_extension(extension)
                .expect("syntax");
            let mut highlighter = syntect::easy::HighlightLines::new(syntax, theme);
            let tokens = highlighter.highlight_line(line, &syntaxes).expect("tokens");
            for word in [keyword, "greet", "hello", "note"] {
                let (style, _) = tokens
                    .iter()
                    .find(|(_, part)| part.contains(word))
                    .expect("token");
                for palette in &crate::theme::PALETTES {
                    let color = syntax_color(style.foreground, palette);
                    for background in [palette.base, palette.current_line] {
                        let ratio = contrast(color, background);
                        assert!(ratio >= 4.5, "{} {extension} {word}: {ratio}", palette.id);
                    }
                }
            }
        }
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |color| {
            let rgb = egui::Rgba::from(color);
            0.2126 * rgb.r() + 0.7152 * rgb.g() + 0.0722 * rgb.b()
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn sample() -> String {
        let mut text = String::from("use std::fmt;\n/* header */\n");
        for index in 0..40 {
            text.push_str(&format!(
                "// comment {index}\nfn item_{index}(x: u32) -> String {{\n    let s = \"value {index}\";\n    /* note */ format!(\"{{}}{{}}\", s, x)\n}}\n"
            ));
        }
        text
    }

    #[test]
    fn incremental_matches_full_highlight() {
        let syntaxes = SyntaxSet::load_defaults_newlines();
        let themes = ThemeSet::load_defaults();
        let syntax = syntaxes
            .find_syntax_by_extension("rs")
            .expect("rust syntax");
        let font = FontId::monospace(14.0);
        let source = Source {
            syntax,
            syntax_set: &syntaxes,
            theme: &themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: 18.0,
            gaps: &[],
            wrap: f32::INFINITY,
        };
        let mut text = sample();
        assert!(text.lines().count() >= 200);
        let mut incremental = Highlight::default();
        incremental.update_if_changed(&text, &source);
        let inserts = ["\"", "/*", "*/", "\n", "x", "}", "'", "//", "{"];
        let mut seed: u64 = 12345;
        let mut next = move |bound: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).expect("fits") % bound.max(1)
        };
        for _ in 0..30 {
            let mut at = next(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            if next(3) == 0 && at < text.len() {
                let mut end = (at + 1 + next(6)).min(text.len());
                while !text.is_char_boundary(end) {
                    end += 1;
                }
                text.replace_range(at..end, "");
            } else {
                text.insert_str(at, inserts[next(inserts.len())]);
            }
            incremental.update_if_changed(&text, &source);
            let mut full = Highlight::default();
            full.update_if_changed(&text, &source);
            assert_eq!(incremental.job.text, full.job.text);
            assert_eq!(incremental.job.sections, full.job.sections);
            assert_eq!(incremental.rows, full.rows);
            assert_eq!(incremental.inert, full.inert);
        }
    }

    /// A galley points into the font atlas, which starts over when the theme switches
    /// between dark and light: the code was drawn as pieces of other glyphs.
    #[test]
    fn a_new_font_atlas_lays_the_text_out_again() {
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let font = FontId::monospace(14.0);
        let source = plain_source(&syntaxes, &themes, &font, &[]);
        let glyphs = |galley: &Galley| -> Vec<_> {
            let rows = galley.rows.iter();
            rows.flat_map(|row| row.glyphs.iter().map(|glyph| glyph.uv_rect))
                .collect()
        };
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Dark);
        let mut highlight = Highlight::default();
        let mut frame = |before: &str| {
            let mut drawn = None;
            let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                ui.label(before);
                let galley = highlight.galley(ui, "let code = 1;\n", &source);
                let job = highlight.job.clone();
                let fresh = ui.fonts_mut(|fonts| fonts.layout_job(job));
                assert_eq!(glyphs(&galley), glyphs(&fresh), "after {before:?}");
                drawn = Some(galley);
            });
            drawn.expect("the frame ran")
        };
        // The label takes room in the atlas first, so that the glyphs move in the next one.
        let dark = frame("Some other text 0123456789");
        assert!(Arc::ptr_eq(&dark, &frame("")), "kept while nothing changed");
        ctx.set_theme(egui::Theme::Light);
        let light = frame("");
        assert!(!Arc::ptr_eq(&dark, &light));
        assert!(Arc::ptr_eq(&light, &frame("")), "kept in the new atlas");
    }

    #[test]
    fn another_palette_colors_every_line_again() {
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let font = FontId::monospace(14.0);
        let source = Source {
            syntax: syntaxes
                .find_syntax_by_extension("rs")
                .expect("rust syntax"),
            ..plain_source(&syntaxes, &themes, &font, &[])
        };
        let palette = |light| {
            let mut palettes = crate::theme::PALETTES.iter();
            palettes
                .find(|palette| palette.is_light() == light)
                .expect("a palette of each kind")
        };
        let text = sample();
        let mut switched = Highlight::default();
        switched.update_in(&text, &source, palette(false));
        let dark = switched.rows.clone();
        switched.update_in(&text, &source, palette(true));
        let mut light = Highlight::default();
        light.update_in(&text, &source, palette(true));
        assert_ne!(switched.rows, dark);
        assert_eq!(switched.rows, light.rows);
        assert_eq!(switched.job.sections, light.job.sections);
    }

    fn plain_source<'a>(
        syntaxes: &'a SyntaxSet,
        themes: &'a ThemeSet,
        font: &'a FontId,
        gaps: &'a [(usize, f32)],
    ) -> Source<'a> {
        Source {
            syntax: syntaxes.find_syntax_plain_text(),
            syntax_set: syntaxes,
            theme: &themes.themes["base16-ocean.dark"],
            font,
            row_height: 18.0,
            gaps,
            wrap: f32::INFINITY,
        }
    }

    /// Review of #48: every gap inside a piece of colored text opens, not only the first.
    #[test]
    fn every_gap_in_a_piece_opens() {
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let font = FontId::monospace(14.0);
        let gaps = [(2, 30.0), (4, 20.0)];
        let mut highlight = Highlight::default();
        highlight.update_if_changed("abcdef\n", &plain_source(&syntaxes, &themes, &font, &gaps));
        let opened: Vec<(usize, f32)> = highlight
            .job
            .sections
            .iter()
            .filter(|section| section.leading_space > 0.0)
            .map(|section| (section.byte_range.start.0, section.leading_space))
            .collect();
        assert_eq!(opened, gaps);
        assert_eq!(highlight.job.text, "abcdef\n");
    }

    fn rust_highlight(text: &str, wrap: f32) -> Highlight {
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let font = FontId::monospace(14.0);
        let source = Source {
            syntax: syntaxes
                .find_syntax_by_extension("rs")
                .expect("rust syntax"),
            syntax_set: &syntaxes,
            theme: &themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: 18.0,
            gaps: &[],
            wrap,
        };
        let mut highlight = Highlight::default();
        highlight.update_if_changed(text, &source);
        highlight
    }

    #[test]
    fn strings_and_comments_are_inert() {
        let text = "f(\")\"); // (\n/* ( \n ) */ g(x)\n";
        let highlight = rust_highlight(text, f32::INFINITY);
        let covered: String = text
            .chars()
            .enumerate()
            .filter(|(offset, _)| highlight.inert.iter().any(|range| range.contains(offset)))
            .map(|(_, character)| character)
            .collect();
        assert!(covered.contains("\")\""), "{covered:?}");
        assert!(covered.contains("// ("), "{covered:?}");
        assert!(covered.contains(" ) */"), "{covered:?}");
        assert!(!covered.contains("g(x)"), "{covered:?}");
    }

    #[test]
    fn a_new_wrap_width_keeps_the_colored_pieces() {
        let text = "let value = compute(first, second, third, fourth, fifth, sixth);\n";
        let mut highlight = rust_highlight(text, f32::INFINITY);
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let font = FontId::monospace(14.0);
        let source = Source {
            syntax: syntaxes
                .find_syntax_by_extension("rs")
                .expect("rust syntax"),
            syntax_set: &syntaxes,
            theme: &themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: 18.0,
            gaps: &[],
            wrap: 120.0,
        };
        let (revision, sections) = (highlight.revision, highlight.job.sections.clone());
        highlight.update_if_changed(text, &source);
        assert_eq!(highlight.revision, revision, "nothing was colored again");
        assert_eq!(highlight.job.sections, sections);
        assert!((highlight.job.wrap.max_width - 120.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_bracket_pair_is_found_again_only_when_something_moved() {
        let mut highlight = rust_highlight("f(a)\n", f32::INFINITY);
        let pair = highlight.bracket_pair(1);
        assert_eq!(pair, Some(crate::brackets::Pair { at: 1, mate: 3 }));
        highlight.job.text = "zzzz".into();
        assert_eq!(highlight.bracket_pair(1), pair, "served from the cache");
        assert_eq!(
            highlight.bracket_pair(2),
            None,
            "a moved caret searches again"
        );
    }

    #[test]
    fn the_wrap_width_reaches_the_layout() {
        let text = "let value = compute(first, second, third, fourth, fifth, sixth);\n";
        assert_eq!(
            rust_highlight(text, f32::INFINITY).job.wrap.max_width,
            f32::INFINITY
        );
        assert!((rust_highlight(text, 120.0).job.wrap.max_width - 120.0).abs() < f32::EPSILON);
    }

    fn php_highlight(text: &str, highlight: &mut Highlight) {
        let syntaxes = SyntaxSet::load_defaults_newlines();
        let themes = ThemeSet::load_defaults();
        let font = FontId::monospace(14.0);
        let source = Source {
            syntax: syntaxes
                .find_syntax_by_extension("php")
                .expect("php syntax"),
            syntax_set: &syntaxes,
            theme: &themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: 18.0,
            gaps: &[],
            wrap: f32::INFINITY,
        };
        highlight.update_if_changed(text, &source);
    }

    /// The pieces in the color of a tag in a multi-line doc block.
    fn tagged(text: &str) -> Vec<String> {
        let mut reference = Highlight::default();
        php_highlight("<?php\n/**\n * @param\n */\n", &mut reference);
        let color_of = |highlight: &Highlight, word: &str| {
            let at = highlight.job.text.find(word).expect("in the text");
            highlight
                .job
                .sections
                .iter()
                .find(|section| {
                    (section.byte_range.start.0..section.byte_range.end.0).contains(&at)
                })
                .map(|section| section.format.color)
                .expect("colored")
        };
        let tag = color_of(&reference, "@param");
        assert_ne!(
            tag,
            color_of(&reference, " */"),
            "the theme tells tags apart"
        );
        let mut highlight = Highlight::default();
        php_highlight(text, &mut highlight);
        highlight
            .job
            .sections
            .iter()
            .filter(|section| section.format.color == tag)
            .map(|section| {
                highlight.job.text[section.byte_range.start.0..section.byte_range.end.0].to_owned()
            })
            .filter(|piece| piece.starts_with('@'))
            .collect()
    }

    #[test]
    fn tags_are_colored_in_every_doc_comment() {
        assert_eq!(tagged("<?php\n/** @var User $user */\n$a = 1;\n"), ["@var"]);
        assert_eq!(
            tagged("<?php\nclass A {\n    /** Finds users.\n     * @return int\n     */\n}\n"),
            ["@return"]
        );
        assert_eq!(
            tagged("<?php\n/**\n * @phpstan-type Id int\n * {@see A} @ORM\\Column\n */\n"),
            ["@phpstan-type", "@see", "@ORM\\Column"]
        );
        assert_eq!(tagged("<?php\n/** mail a@b.com */\n"), [""; 0]);
    }

    #[test]
    fn tags_are_not_colored_outside_doc_comments() {
        for text in [
            "<?php\n/* @param a */\n",
            "<?php\n/*\n @param a\n */\n",
            "<?php\n// @param a\n",
            "<?php\n/**/ $a = 1; // @param\n",
            "<?php\n$a = '/** @param */';\n",
            "<?php\n// /** @param\n",
        ] {
            assert_eq!(tagged(text), [""; 0], "{text:?}");
        }
    }

    #[test]
    fn incremental_matches_full_highlight_of_doc_comments() {
        let mut text = String::from("<?php\n");
        for index in 0..12 {
            text.push_str(&format!(
                "/** @var int $a{index} */\n$a = {index};\n/** Text\n * @return int\n */\n/* @x */\n"
            ));
        }
        let mut incremental = Highlight::default();
        php_highlight(&text, &mut incremental);
        for (at, insert) in [
            (6, "/*"),
            (40, "*/"),
            (6, "/** "),
            (90, "\n"),
            (12, "*/"),
            (6, "'"),
        ] {
            let mut at = at.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            text.insert_str(at, insert);
            php_highlight(&text, &mut incremental);
            let mut full = Highlight::default();
            php_highlight(&text, &mut full);
            assert_eq!(
                incremental.job.sections, full.job.sections,
                "after {insert:?}"
            );
            assert_eq!(incremental.inert, full.inert);
        }
    }
}
