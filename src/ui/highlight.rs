//! Incremental syntax coloring that keeps the layout of each line.

#[cfg(test)]
mod line_tests;
mod markdown;

use crate::grammars;

use crate::{
    Color32, FontId, LayoutJob, LinesWithEndings, SyntaxSet, TextFormat, pal, theme::Palette,
};
use eframe::egui::{self, text::Galley};
use markdown::{Element, Fences, Kind, Piece, Pieces};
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

/// A state that the lines before and after a boundary share.
type State = Option<Arc<Snapshot>>;

fn same_state(a: &State, b: &State) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (None, None) => true,
        _ => false,
    }
}

/// A range of the bytes of a line, with its color.
type Part = (Range<usize>, Color32);

struct Line {
    text: String,
    /// What its colors come from, with the state before it if a grammar goes on from there.
    pieces: Box<[Piece]>,
    before: State,
    /// The state after it, if it has text in a language with a grammar.
    after: State,
    parts: Vec<Part>,
    runs: Vec<MapRun>,
    /// Byte ranges of the line inside a string or a comment.
    inert: Vec<Range<usize>>,
    /// The gaps in the line, by the characters before them.
    gaps: Vec<(usize, f32)>,
    laid_out: Option<LaidOutLine>,
}

/// The layout of a line, without the line break unless it ends the text.
struct LaidOutLine {
    place: Place,
    galley: Arc<Galley>,
}

/// Whether a line is at an end of the text, where egui lays it out in another way.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Place {
    first: bool,
    last: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MapRun {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) color: Color32,
}

#[derive(Default)]
pub(crate) struct Highlight {
    /// The whole text, shared with the galley.
    job: Arc<LayoutJob>,
    pub(super) rows: Vec<Vec<MapRun>>,
    lines: Vec<Line>,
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
    #[cfg(test)]
    work: Work,
}

/// How much was done since the start, for tests of what an edit costs.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Work {
    colored: usize,
    laid_out: usize,
}

/// The last layout, and what tells that the layouts of the lines can still be used.
struct LaidOut {
    /// None once the text or something else that the layout depends on changed.
    galley: Option<Arc<Galley>>,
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
            FontId::monospace(crate::theme::text::SMALL),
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
        match &self.laid_out {
            Some(last)
                if last.scale.to_bits() == scale.to_bits() && Arc::ptr_eq(&last.probe, &probe) =>
            {
                if let Some(galley) = &last.galley {
                    return Arc::clone(galley);
                }
            }
            _ => self.forget_layouts(),
        }
        let galley = self.lay_out(ui, scale);
        self.laid_out = Some(LaidOut {
            galley: Some(Arc::clone(&galley)),
            scale,
            probe,
        });
        galley
    }

    /// Lays out the lines that have no layout and joins all of them. The result is what egui
    /// makes of the whole text, but egui forgets the lines once nobody asks for them.
    fn lay_out(&mut self, ui: &egui::Ui, scale: f32) -> Arc<Galley> {
        if self.lines.is_empty() {
            return ui.fonts_mut(|fonts| fonts.layout_job((*self.job).clone()));
        }
        let count = self.lines.len();
        // A joined galley needs the rows of a line, not its text, which would be kept twice.
        let no_text = Arc::new(LayoutJob::default());
        let mut galleys = Vec::with_capacity(count);
        for (index, line) in self.lines.iter_mut().enumerate() {
            let place = Place {
                first: index == 0,
                last: index + 1 == count,
            };
            if let Some(kept) = &line.laid_out
                && kept.place == place
            {
                galleys.push(Arc::clone(&kept.galley));
                continue;
            }
            let job = line.job(
                place,
                &self.font,
                (self.row_height, self.job.wrap.max_width),
            );
            let mut galley = Arc::unwrap_or_clone(ui.fonts_mut(|fonts| fonts.layout_job(job)));
            galley.job = Arc::clone(&no_text);
            let galley = Arc::new(galley);
            galleys.push(Arc::clone(&galley));
            line.laid_out = Some(LaidOutLine { place, galley });
            #[cfg(test)]
            {
                self.work.laid_out += 1;
            }
        }
        Arc::new(Galley::concat(Arc::clone(&self.job), &galleys, scale))
    }

    /// Lays out every line again, as none looks the way it did.
    fn forget_layouts(&mut self) {
        for line in &mut self.lines {
            line.laid_out = None;
        }
    }

    /// Joins the lines again.
    fn forget_galley(&mut self) {
        if let Some(last) = &mut self.laid_out {
            last.galley = None;
        }
    }

    /// Colors the text again only when it differs from what was colored last.
    fn update_if_changed(&mut self, text: &str, source: &Source<'_>) {
        self.update_in(text, source, pal());
    }

    fn update_in(&mut self, text: &str, source: &Source<'_>, palette: &'static Palette) {
        let resized =
            self.font != *source.font || self.row_height.to_bits() != source.row_height.to_bits();
        if self.palette != palette.id {
            // No line keeps its colors.
            self.palette = palette.id;
            self.lines.clear();
            self.update(text, source, palette);
        } else if self.job.text != text || resized || self.gaps != source.gaps {
            self.update(text, source, palette);
        }
        let rewrapped = self.wrap.to_bits() != source.wrap.to_bits();
        if rewrapped {
            // Only the layout changes, as while a window is resized: the colored pieces stay.
            self.wrap = source.wrap;
            Arc::make_mut(&mut self.job).wrap.max_width = wrap_width(source.wrap);
            self.forget_galley();
        }
        if resized || rewrapped {
            self.forget_layouts();
        }
    }

    /// Colors the lines that an edit changed. A line stays as it is if its text, the elements
    /// in it and the state of the grammar before it are the same.
    fn update(&mut self, text: &str, source: &Source<'_>, palette: &Palette) {
        self.forget_galley();
        self.revision += 1;
        let new_lines: Vec<&str> = LinesWithEndings::from(text).collect();
        let mut painter = Painter::new(source, palette);
        let pieces = painter.languages.pieces(text, &new_lines, Fences::Colored);
        let mut head = std::mem::take(&mut self.lines);
        let (old_len, new_len) = (head.len(), new_lines.len());
        let prefix = head
            .iter()
            .zip(&new_lines)
            .take_while(|(old, new)| old.text == **new)
            .count();
        let suffix = head
            .iter()
            .rev()
            .zip(new_lines.iter().rev())
            .take(old_len.min(new_len) - prefix)
            .take_while(|(old, new)| old.text == **new)
            .count();
        let tail = head.split_off(old_len - suffix);
        head.truncate(prefix);
        // The line with the same text for each new one, if there is one.
        let old_lines = head
            .into_iter()
            .map(Some)
            .chain((prefix + suffix..new_len).map(|_| None))
            .chain(tail.into_iter().map(Some));
        let mut state = None;
        self.lines.reserve(new_len);
        for ((text, pieces), old) in new_lines.into_iter().zip(pieces.lines()).zip(old_lines) {
            let goes_on = pieces
                .iter()
                .any(|piece| matches!(piece.kind, Kind::Embedded { starts: false, .. }));
            let before = if goes_on { state.clone() } else { None };
            let kept = old.filter(|old| *old.pieces == *pieces && same_state(&old.before, &before));
            let line = kept.unwrap_or_else(|| {
                #[cfg(test)]
                {
                    self.work.colored += 1;
                }
                painter.line(text, pieces, before)
            });
            if line.after.is_some() {
                state.clone_from(&line.after);
            }
            self.lines.push(line);
        }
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
        let mut job = LayoutJob {
            first_row_min_height: source.row_height,
            wrap: egui::text::TextWrapping {
                max_width: wrap_width(source.wrap),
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
        // The gaps are ordered by offset, like the lines: walk both together.
        let mut gaps = source.gaps.iter().peekable();
        let mut offset = 0;
        for line in &mut self.lines {
            for range in &line.inert {
                let start = offset + line.text[..range.start].chars().count();
                let end = start + line.text[range.clone()].chars().count();
                match self.inert.last_mut() {
                    Some(last) if last.end == start => last.end = end,
                    _ => self.inert.push(start..end),
                }
            }
            let next = offset + line.text.chars().count();
            let mut own = Vec::new();
            while let Some(&(at, width)) = gaps.next_if(|(at, _)| *at < next) {
                if let Some(at) = at.checked_sub(offset) {
                    own.push((at, width));
                }
            }
            if line.gaps != own {
                line.gaps = own;
                line.laid_out = None;
            }
            line.append_to(&mut job, line.text.len(), (source.font, source.row_height));
            self.rows.push(line.runs.clone());
            offset = next;
        }
        self.job = Arc::new(job);
    }
}

/// The width that egui wraps at when it is asked for this one.
fn wrap_width(width: f32) -> f32 {
    width.round()
}

impl Line {
    /// Adds the line up to the byte `end` in its colors, with its gaps.
    fn append_to(&self, job: &mut LayoutJob, end: usize, (font, row_height): (&FontId, f32)) {
        let mut gaps = self.gaps.iter().peekable();
        let mut offset = 0;
        for (range, color) in &self.parts {
            let piece = &self.text[range.clone()];
            let format = TextFormat {
                font_id: font.clone(),
                line_height: Some(row_height),
                color: *color,
                ..Default::default()
            };
            // A part after the end is added empty: it can have a gap, and a line without any
            // part would have no height.
            let shown = |from: usize, to: usize| {
                &self.text[(range.start + from).min(end)..(range.start + to).min(end)]
            };
            let length = piece.chars().count();
            let (mut from, mut space) = (0, 0.0);
            while let Some(&(at, width)) = gaps.next_if(|(at, _)| *at < offset + length) {
                let split = piece
                    .char_indices()
                    .nth(at - offset)
                    .map_or(piece.len(), |(byte, _)| byte);
                job.append(shown(from, split), space, format.clone());
                (from, space) = (split, width);
            }
            job.append(shown(from, piece.len()), space, format);
            offset += length;
        }
    }

    /// The job for the line alone, cut as egui cuts a text into paragraphs: only the last one
    /// has its line break, and only the first one a minimum height.
    fn job(&self, place: Place, font: &FontId, (row_height, wrap): (f32, f32)) -> LayoutJob {
        let mut job = LayoutJob {
            first_row_min_height: if place.first { row_height } else { 0.0 },
            wrap: egui::text::TextWrapping {
                max_width: wrap,
                ..Default::default()
            },
            ..Default::default()
        };
        let end = if place.last {
            self.text.len()
        } else {
            self.text.trim_end_matches('\n').len()
        };
        self.append_to(&mut job, end, (font, row_height));
        job
    }
}

/// The grammars that a text needs.
struct Languages<'a> {
    /// The language of the text itself.
    syntax: &'a SyntaxReference,
    set: &'a SyntaxSet,
    html: Option<Scope>,
    known: Vec<(Scope, &'a SyntaxReference, &'a SyntaxSet)>,
    /// The language of each fence that was looked up.
    fences: Vec<(String, Option<Scope>)>,
}

impl<'a> Languages<'a> {
    fn new(syntax: &'a SyntaxReference, set: &'a SyntaxSet) -> Self {
        let html = set.find_syntax_by_name("HTML");
        let known = std::iter::once(syntax).chain(html);
        Self {
            syntax,
            set,
            html: html.map(|syntax| syntax.scope),
            known: known.map(|syntax| (syntax.scope, syntax, set)).collect(),
            fences: Vec::new(),
        }
    }

    /// What the parts of the text are. `lines` are the lines of `text`.
    fn pieces(&mut self, text: &str, lines: &[&str], fences: Fences) -> Pieces {
        if is_markdown(self.syntax) {
            Pieces::of(text, self, fences)
        } else {
            Pieces::of_code(lines.iter().copied(), self.syntax.scope)
        }
    }

    fn html(&self) -> Option<Scope> {
        self.html
    }

    fn of_fence(&mut self, fence: &str) -> Option<Scope> {
        if let Some((_, language)) = self.fences.iter().find(|(known, _)| known == fence) {
            return *language;
        }
        let language = grammars::grammar(self.set, fence).map(|(syntax, set)| {
            if self.find(syntax.scope).is_none() {
                self.known.push((syntax.scope, syntax, set));
            }
            syntax.scope
        });
        self.fences.push((fence.to_owned(), language));
        language
    }

    fn is_markdown(&self, language: Scope) -> bool {
        self.find(language)
            .is_some_and(|(syntax, _)| is_markdown(syntax))
    }

    fn find(&self, language: Scope) -> Option<(&'a SyntaxReference, &'a SyntaxSet)> {
        self.known
            .iter()
            .find(|(scope, ..)| *scope == language)
            .map(|(_, syntax, set)| (*syntax, *set))
    }
}

fn is_markdown(syntax: &SyntaxReference) -> bool {
    syntax.name == "Markdown"
}

/// Gives lines their colors.
struct Painter<'a> {
    languages: Languages<'a>,
    highlighter: Highlighter<'a>,
    palette: &'a Palette,
    /// The color of each of [`Element::ALL`].
    elements: [Color32; Element::ALL.len()],
}

impl<'a> Painter<'a> {
    fn new(source: &Source<'a>, palette: &'a Palette) -> Self {
        Self::with((source.syntax, source.syntax_set, source.theme), palette)
    }

    fn with(
        (syntax, set, theme): (&'a SyntaxReference, &'a SyntaxSet, &'a Theme),
        palette: &'a Palette,
    ) -> Self {
        let highlighter = Highlighter::new(theme);
        let elements = Element::ALL.map(|element| {
            let style = highlighter.style_for_stack(element.scopes().as_slice());
            syntax_color(style.foreground, palette)
        });
        Self {
            languages: Languages::new(syntax, set),
            highlighter,
            palette,
            elements,
        }
    }

    fn line(&self, text: &str, pieces: &[Piece], before: State) -> Line {
        let mut parts = Vec::with_capacity(pieces.len());
        let mut inert = Vec::new();
        let mut state = before.as_deref().cloned();
        let mut embeds = false;
        for piece in pieces {
            let (language, within, starts) = match piece.kind {
                Kind::Element(element) => {
                    parts.push((piece.range.clone(), self.elements[element as usize]));
                    continue;
                }
                Kind::Embedded {
                    language,
                    within,
                    starts,
                } => (language, within, starts),
            };
            let Some((syntax, set)) = self.languages.find(language) else {
                parts.push((piece.range.clone(), self.palette.muted));
                continue;
            };
            embeds = true;
            if starts {
                state = None;
            }
            let state = state.get_or_insert_with(|| self.start(syntax, within));
            let start = piece.range.start;
            let (colored, quiet) = self.code(&text[piece.range.clone()], (syntax, set), state);
            let shift = |range: Range<usize>| start + range.start..start + range.end;
            parts.extend(
                colored
                    .into_iter()
                    .map(|(range, color)| (shift(range), color)),
            );
            for range in quiet {
                extend(&mut inert, shift(range));
            }
        }
        Line {
            text: text.to_owned(),
            pieces: pieces.into(),
            before,
            after: state.filter(|_| embeds).map(Arc::new),
            runs: runs(text, &parts),
            parts,
            inert,
            gaps: Vec::new(),
            laid_out: None,
        }
    }

    /// The state at the start of a text in a language.
    fn start(&self, syntax: &SyntaxReference, within: Option<Element>) -> Snapshot {
        let around = within.map_or_else(ScopeStack::new, Element::scopes);
        Snapshot {
            parse: ParseState::new(syntax),
            color: HighlightState::new(&self.highlighter, around),
            scopes: ScopeStack::new(),
            doc: false,
        }
    }

    /// The colors of a line of code, or a part of one, and where it is inside a string or a
    /// comment. Advances `state` past it.
    fn code(
        &self,
        text: &str,
        (syntax, set): (&SyntaxReference, &SyntaxSet),
        state: &mut Snapshot,
    ) -> (Vec<Part>, Vec<Range<usize>>) {
        let Ok(ops) = state.parse.parse_line(text, set) else {
            return (vec![(0..text.len(), self.palette.muted)], Vec::new());
        };
        let zones = zones(text, &ops, &mut state.scopes, &mut state.doc);
        let colored = RangedHighlightIterator::new(&mut state.color, &ops, text, &self.highlighter)
            .map(|(style, _, range)| (range, syntax_color(style.foreground, self.palette)))
            .collect::<Vec<_>>();
        // The PHP grammar sees a doc comment only when its first line ends at `/**`.
        let colored = if syntax.name == "PHP" {
            let tags = tags(text, &zones.doc);
            color_tags(colored, &tags, (&self.highlighter, self.palette))
        } else {
            colored
        };
        (colored, zones.inert)
    }
}

/// The colored parts of a line as the minimap draws them.
fn runs(text: &str, parts: &[Part]) -> Vec<MapRun> {
    let mut runs = Vec::new();
    let mut column = 0;
    for (range, color) in parts {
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
    runs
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
    parts: Vec<Part>,
    tags: &[Range<usize>],
    (highlighter, palette): (&Highlighter<'_>, &Palette),
) -> Vec<Part> {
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
    grammar: (&SyntaxReference, &SyntaxSet, &Theme),
    look: (f32, f32),
) -> Vec<LayoutJob> {
    if is_markdown(grammar.0) {
        return markdown_lines(text, grammar, look, Fences::Colored);
    }
    let (syntax, set, theme) = grammar;
    let palette = pal();
    let mut highlighter = syntect::easy::HighlightLines::new(syntax, theme);
    LinesWithEndings::from(text)
        .map(|line| {
            let tokens = highlighter
                .highlight_line(line, set)
                .unwrap_or_else(|_| vec![(syntect::highlighting::Style::default(), line)]);
            let tokens = tokens
                .into_iter()
                .map(|(style, token)| (token, syntax_color(style.foreground, palette)));
            line_job(tokens, look)
        })
        .collect()
}

/// [`colored_lines`] for Markdown.
fn markdown_lines(
    text: &str,
    grammar: (&SyntaxReference, &SyntaxSet, &Theme),
    look: (f32, f32),
    fences: Fences,
) -> Vec<LayoutJob> {
    let mut painter = Painter::with(grammar, pal());
    let pieces = painter.languages.pieces(text, &[], fences);
    let mut state = None;
    LinesWithEndings::from(text)
        .zip(pieces.lines())
        .map(|(text, pieces)| {
            let line = painter.line(text, pieces, state.take());
            state.clone_from(&line.after);
            let parts = line.parts.iter();
            line_job(
                parts.map(|(range, color)| (&text[range.clone()], *color)),
                look,
            )
        })
        .collect()
}

/// A line without its ending, its first token set in by `indent`.
fn line_job<'t>(
    tokens: impl Iterator<Item = (&'t str, Color32)>,
    (size, mut indent): (f32, f32),
) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (token, color) in tokens {
        let token = token.trim_end_matches(['\n', '\r']);
        if token.is_empty() {
            continue;
        }
        let format = TextFormat {
            font_id: FontId::monospace(size),
            color,
            ..TextFormat::default()
        };
        job.append(token, std::mem::take(&mut indent), format);
    }
    job
}

/// The whole `text` laid out as one piece, colored like [`colored_lines`]. Fences in Markdown
/// have one color, as the text is fenced code itself.
pub(crate) fn colored_text(
    text: &str,
    grammar: (&SyntaxReference, &SyntaxSet, &Theme),
    size: f32,
) -> LayoutJob {
    let lines = if is_markdown(grammar.0) {
        markdown_lines(text, grammar, (size, 0.0), Fences::Plain)
    } else {
        colored_lines(text, grammar, (size, 0.0))
    };
    let mut whole = LayoutJob::default();
    for (index, line) in lines.iter().enumerate() {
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
                let job = (*highlight.job).clone();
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
        Arc::make_mut(&mut highlight.job).text = "zzzz".into();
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

/// The stages between a text and what is drawn of it, timed one by one. See [`crate::timing`].
#[cfg(test)]
pub(crate) mod timings {
    use super::{Highlight, Source};
    use crate::RunUiQuiet as _;
    use crate::timing::{self, Times};
    use eframe::egui::{FontId, Galley, RawInput};
    use std::hint::black_box;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use syntect::{highlighting::ThemeSet, parsing::SyntaxSet};

    pub(crate) const STAGES: [&str; 3] = ["Color", "Rebuild", "Layout"];

    /// The times of [`STAGES`] for a Markdown text that was not shown before, laid out without
    /// wrapping as the editor does by default.
    pub(crate) fn stages(text: &str) -> [Times; 3] {
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let font = FontId::monospace(14.0);
        let source = Source {
            syntax: crate::ui::editor::syntax_for(&syntaxes, Path::new("sample.md")),
            syntax_set: &syntaxes,
            theme: &themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: 22.0,
            gaps: &[],
            wrap: f32::INFINITY,
        };
        let ctx = timing::context();
        timing::measure(|| {
            let mut highlight = Highlight::default();
            let start = Instant::now();
            highlight.update_if_changed(text, &source);
            let updated = start.elapsed();
            // Coloring ends with a rebuild; another one tells how much of it that was.
            let start = Instant::now();
            highlight.rebuild(&source);
            let rebuilt = start.elapsed();
            // egui forgets layouts that a frame did not use.
            for _ in 0..2 {
                let _ = ctx.run_ui_quiet(RawInput::default(), |_| {});
            }
            let mut laid_out = Duration::ZERO;
            let _ = ctx.run_ui_quiet(RawInput::default(), |ui| {
                let start = Instant::now();
                black_box(ui.fonts_mut(|fonts| fonts.layout_job((*highlight.job).clone())));
                laid_out = start.elapsed();
            });
            [updated.saturating_sub(rebuilt), rebuilt, laid_out]
        })
    }

    /// Coloring with fenced code in one color, which tells what the elements alone take.
    #[test]
    #[ignore = "measures the colors of a text; run it alone in release mode"]
    fn element_timings() {
        let (syntaxes, themes) = (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        );
        let syntax = syntaxes.find_syntax_by_name("Markdown").expect("Markdown");
        let theme = &themes.themes["base16-ocean.dark"];
        timing::print_head("Colors without fenced code");
        for sample in timing::documents() {
            let times = timing::measure(|| {
                let start = Instant::now();
                let mut painter = super::Painter::with((syntax, &syntaxes, theme), crate::pal());
                let pieces = painter
                    .languages
                    .pieces(&sample.text, &[], super::Fences::Plain);
                let lines = super::LinesWithEndings::from(&sample.text).zip(pieces.lines());
                let lines: Vec<_> = lines
                    .map(|(text, pieces)| painter.line(text, pieces, None))
                    .collect();
                black_box(lines);
                [start.elapsed()]
            });
            timing::print_row(&sample.name, "Color", &times[0]);
        }
    }

    /// The text as it was last laid out.
    pub(crate) fn galley(highlight: &Highlight) -> Option<Arc<Galley>> {
        let laid_out = highlight.laid_out.as_ref()?;
        laid_out.galley.clone()
    }

    #[test]
    #[ignore = "measures the stages of drawing a text; run it alone in release mode"]
    fn text_stage_timings() {
        timing::print_head("Text stages");
        for sample in timing::documents() {
            for (stage, times) in STAGES.iter().zip(&stages(&sample.text)) {
                timing::print_row(&sample.name, stage, times);
            }
        }
    }
}
