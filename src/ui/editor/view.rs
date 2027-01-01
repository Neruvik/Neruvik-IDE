//! The editor of one document: its text with the gutter, the folds and the carets, as it is
//! drawn for a frame. What was done in it comes back as an [`Edit`] for the app to act on.

use super::super::highlight::{Highlight, Source};
use super::{editor_selection, refresh_folds, set_editor_selection, widget_selection};
use crate::folding::{Block, Kind, Projection};
use crate::foldview::{Command as FoldCommand, Settled};
use crate::menu;
use crate::theme::text;
use crate::{
    App, CCursor, CCursorRange, Color32, Context, Document, FontId, Operation, Path, RichText,
    Stroke, SyntaxSet, Ui, carets::Carets, language, pal,
};
use egui::text::CharIndex;
use neruvik_editor::gutter::{
    self, Annotation, CaretLine, Cell, ColorRole, Column, Columns, Decoration, Extent, Fill, Fold,
    Gutter, LineRows, Mark, Place, Side,
};
use std::sync::Arc;

/// Where the code editor scrolls this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scroll {
    Stay,
    /// The cursor was moved by a jump: its line comes to the middle.
    Line,
    /// A caret was added out of view: the primary caret comes into view.
    Caret,
}

/// Space on each side of a fold's marker text.
pub(super) const BADGE_PADDING: f32 = 6.0;

/// `… 3 lines`: what a fold hides.
pub(super) fn lines_label(hidden: usize) -> String {
    crate::i18n::plural("editor.fold.hidden_lines", hidden)
}

/// Where the active editor's text was drawn in the last frame, so QA scenarios can point
/// at it.
#[derive(Clone)]
pub struct Layout {
    origin: egui::Pos2,
    clip: egui::Rect,
    galley: Arc<egui::Galley>,
}

impl Layout {
    fn of(output: &crate::text_edit::TextEditOutput) -> Self {
        Self {
            origin: output.galley_pos,
            clip: output.text_clip_rect,
            galley: Arc::clone(&output.galley),
        }
    }

    fn id() -> egui::Id {
        egui::Id::unique("editor-layout")
    }

    fn store(self, ctx: &Context) {
        ctx.data_mut(|data| data.insert_temp(Self::id(), self));
    }

    pub fn load(ctx: &Context) -> Option<Self> {
        ctx.data(|data| data.get_temp(Self::id()))
    }

    /// The text as drawn, without the lines hidden in folds.
    pub fn text(&self) -> &str {
        self.galley.text()
    }

    /// Outline the characters between two offsets of [`Self::text`] on one line.
    fn outline(&self, ui: &Ui, range: std::ops::Range<usize>) {
        let at = |offset| {
            self.galley
                .pos_from_cursor(CCursor::new(offset))
                .translate(self.origin.to_vec2())
        };
        ui.painter().with_clip_rect(self.clip).rect_stroke(
            at(range.start).union(at(range.end)),
            2.0,
            Stroke::new(1.0_f32, pal().accent),
            egui::StrokeKind::Outside,
        );
    }

    /// The screen position of the character at this offset of [`Self::text`].
    pub fn position(&self, offset: usize) -> egui::Pos2 {
        self.galley
            .pos_from_cursor(CCursor::new(offset))
            .translate(self.origin.to_vec2())
            .center()
    }
}

/// Outline the match at the caret. While Find has the focus, the editor draws no caret or
/// selection that would show it.
pub(crate) fn outline_match(ui: &Ui, tab: &Document, query: &str) {
    let found = !query.is_empty()
        && tab.text[crate::byte_at(&tab.text, tab.view.cursor)..].starts_with(query);
    if let Some(layout) = Layout::load(ui.ctx()).filter(|_| found) {
        let end = tab.view.cursor + query.chars().count();
        layout.outline(
            ui,
            tab.view.folds.to_display(tab.view.cursor)..tab.view.folds.to_display(end),
        );
    }
}

/// Draws the spaces and tabs of the rows in view of a laid-out text.
fn paint_blanks(painter: &egui::Painter, galley: &egui::Galley, origin: egui::Pos2) {
    let clip = painter.clip_rect();
    for row in &galley.rows {
        let area = row.rect().translate(origin.to_vec2());
        if area.bottom() < clip.top() {
            continue;
        }
        if area.top() > clip.bottom() {
            break;
        }
        for (column, glyph) in row.glyphs.iter().enumerate() {
            let sign = match glyph.chr {
                ' ' => "\u{b7}",
                '\t' => "\u{2192}",
                _ => continue,
            };
            let left = origin.x + row.pos.x + row.x_offset(CharIndex(column));
            painter.text(
                egui::pos2(left, area.center().y),
                egui::Align2::LEFT_CENTER,
                sign,
                FontId::monospace(text::CODE),
                pal().muted,
            );
        }
    }
}

/// The tab's folds while the text edit holds the display text instead of the real one.
#[derive(Clone, Copy)]
pub(super) struct Folded<'a> {
    projection: &'a Projection,
    real: &'a str,
}

/// The gutter beside the text of a view.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Margin<'a> {
    Numbers,
    /// Marks and fold arrows without the line numbers.
    Marks,
    /// These columns in a place of their own on screen, which the text does not scroll
    /// under. Decorated lines reach across it.
    Beside(&'a Columns, egui::Rect),
}

/// How a view of a document looks and what is laid around its text.
#[derive(Clone, Debug)]
pub(crate) struct Look<'a> {
    pub(crate) font: FontId,
    pub(crate) row_height: f32,
    pub(crate) margin: Margin<'a>,
    /// A band behind the caret's line.
    pub(crate) current_line: bool,
    /// Long lines continue on the next row instead of running off the right edge.
    pub(crate) wrap: bool,
    /// Backgrounds behind the shown text.
    pub(crate) decorations: &'a [Decoration],
    /// Spaces and tabs are drawn.
    pub(crate) blanks: bool,
    /// Lines of the shown text that belong together, marked with a bar in the gutter.
    pub(crate) block: Option<std::ops::RangeInclusive<usize>>,
}

/// What the context menu offers besides the entries of every file.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Menu {
    /// The file's server can answer a trace.
    pub(super) trace: bool,
    pub(super) service: Option<&'static str>,
    pub(super) folds: bool,
}

/// Between the end of a line and what the debugger says after it.
const NOTE_GAP: f32 = 24.0;
/// How far below the top of a view its first line starts.
pub(crate) const TEXT_TOP: f32 = 2.0;

/// What the editor needs to draw one view of a document, borrowed from the app for a frame.
pub(super) struct EditorView<'app> {
    pub(super) diagnostics: &'app [DiagnosticMark],
    pub(super) id: egui::Id,
    pub(super) syntax: &'app syntect::parsing::SyntaxReference,
    pub(super) syntax_set: &'app SyntaxSet,
    pub(super) theme: &'app syntect::highlighting::Theme,
    pub(super) look: &'app Look<'app>,
    pub(super) menu: Menu,
    /// The jump to the matching bracket was asked for this frame.
    pub(super) jump_bracket: bool,
    pub(super) scroll: Scroll,
    /// The text changed before the frame, by indentation, a line edit or the carets.
    pub(super) indented: bool,
    /// The suggestion to draw after the caret, in gray.
    pub(super) ghost: Option<&'app str>,
    /// The gutter's marks, on lines of the display text.
    pub(super) marks: &'app [Mark],
    /// What the debugger says after the end of a line of the shown text.
    pub(super) notes: &'app [(usize, String)],
    /// The blame column left of the line numbers, when it is on.
    pub(super) blame: Option<BlameColumn<'app>>,
    /// The blocks of the real text that can be folded.
    pub(super) blocks: &'app [Block],
    pub(super) access: Access,
}

/// What can be done in a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    /// The view that commands act on.
    Front,
    /// Another view on screen: it is edited once it takes the keyboard.
    Beside,
    /// A document that no tab has: it is edited, but nothing is asked about its file.
    Apart,
    /// The text can be selected and copied but not changed.
    Read,
}

/// The gutter's blame column.
#[derive(Clone, Copy)]
pub(super) struct BlameColumn<'app> {
    /// The commit of each line; none while the text has unsaved changes or git has not answered.
    lines: Option<&'app crate::blame::Blame>,
}

/// The blame column of a tab, when the toggle is on. Lines of unsaved text no longer match
/// what git saw, so the column stays empty until the next save.
pub(super) fn blame_column<'a>(
    state: &'a crate::blame::State,
    tab: &Document,
) -> Option<BlameColumn<'a>> {
    state.on.then(|| BlameColumn {
        lines: state.for_file(&tab.relative).filter(|_| !tab.dirty()),
    })
}

/// The width of the blame column: the author, how long ago, and the commit's subject.
pub(super) const BLAME_WIDTH: f32 = 270.0;
pub(super) const BLAME_AUTHOR: f32 = 64.0;
pub(super) const BLAME_AGE: f32 = 44.0;

/// The stripe color of a commit: the same commit always has the same hue.
fn blame_color(commit: &crate::blame::Commit) -> Color32 {
    if commit.uncommitted() {
        return pal().amber;
    }
    let hash = commit.hash.bytes().fold(2_166_136_261_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
    });
    #[expect(
        clippy::cast_precision_loss,
        reason = "a hue out of 360 values is exact in f32"
    )]
    let hue = (hash % 360) as f32 / 360.0;
    egui::ecolor::Hsva::new(hue, 0.5, 0.85, 1.0).into()
}

/// Author, age and subject of a commit, each in its own part of the blame column.
pub(super) fn blame_cells(commit: &crate::blame::Commit) -> Vec<Cell> {
    const AUTHOR: f32 = 8.0;
    const AGE: f32 = AUTHOR + BLAME_AUTHOR + 6.0;
    const SUBJECT: f32 = AGE + BLAME_AGE;
    let author = |text| Cell {
        span: AUTHOR..AGE - 6.0,
        text,
        role: ColorRole::Ink,
    };
    if commit.uncommitted() {
        return vec![author(t!("blame.uncommitted").into_owned())];
    }
    vec![
        author(commit.author.clone()),
        Cell {
            span: AGE..SUBJECT - 4.0,
            text: crate::git::ago(commit.time),
            role: ColorRole::Muted,
        },
        Cell {
            span: SUBJECT..BLAME_WIDTH - 8.0,
            text: commit.summary.clone(),
            role: ColorRole::Muted,
        },
    ]
}

/// The card of a commit, shown while the pointer rests on its lines.
fn blame_card(ui: &mut Ui, commit: &crate::blame::Commit) {
    if commit.uncommitted() {
        ui.label(RichText::new(t!("blame.uncommitted.card")).color(pal().muted));
        return;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(commit.initials())
                .strong()
                .color(pal().accent),
        );
        ui.label(RichText::new(&commit.author).strong());
        ui.label(RichText::new(crate::commit::date(commit.time)).color(pal().muted));
        ui.label(
            RichText::new(commit.short())
                .monospace()
                .color(pal().accent),
        );
    });
    ui.label(RichText::new(&commit.summary).strong());
    ui.label(
        RichText::new(t!("blame.card.hint"))
            .small()
            .color(pal().muted),
    );
}

/// The width of the column of the line numbers, or of the marks alone. Without numbers a
/// breakpoint's dot still gets as much room on each side.
pub(super) fn line_column(line_numbers: bool, font_size: f32) -> Column {
    if line_numbers {
        Column::Numbers {
            width: (font_size * 3.8).round() + 8.0 - gutter::FOLDS_WIDTH,
        }
    } else {
        Column::Strip {
            width: gutter::LINE_MARK * 2.0,
        }
    }
}

/// What the lines of a tab show in the gutter.
pub(super) struct TabLines<'a> {
    fold: Option<&'a Projection>,
    /// The blocks of the real text that can be folded, by their first line.
    blocks: &'a [Block],
    blame: Option<&'a crate::blame::Blame>,
}

impl TabLines<'_> {
    fn real(&self, line: usize) -> usize {
        DisplayLines(self.fold).real(line)
    }
}

impl gutter::Lines for TabLines<'_> {
    fn number(&self, line: usize) -> usize {
        self.real(line) + 1
    }

    fn has_number(&self, line: usize) -> bool {
        self.fold
            .is_none_or(|projection| !projection.stands_for_lines(line))
    }

    fn fold(&self, line: usize) -> Option<Fold> {
        // A closed fold keeps its arrow even when the blocks found now leave it out.
        let closed = self
            .fold
            .is_some_and(|projection| projection.badges().iter().any(|badge| badge.line == line));
        if closed {
            return Some(Fold::Closed);
        }
        self.blocks
            .binary_search_by_key(&self.real(line), |block| block.header)
            .is_ok()
            .then_some(Fold::Open)
    }

    /// A stripe in the commit's color on each line, and on the first line of a run the
    /// author, the age and the subject.
    fn annotation(&self, line: usize) -> Option<Annotation> {
        let blame = self.blame?;
        let real = self.real(line);
        let commit = blame.commit(real)?;
        Some(Annotation {
            stripe: blame_color(commit),
            cells: if blame.starts_run(real) {
                blame_cells(commit)
            } else {
                Vec::new()
            },
        })
    }

    fn annotation_card(&self, ui: &mut Ui, line: usize) {
        if let Some(commit) = self.blame.and_then(|blame| blame.commit(self.real(line))) {
            blame_card(ui, commit);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum EditorMenuAction {
    InlineAgent,
    SaveCopy,
    OpenQuery,
    Save,
    Reload,
    RunRequest,
    RunAll,
    CopyCurl,
    ClearCookies,
    ClearHistory,
    GetToken,
    RefreshToken,
    History,
}

/// What happened in the code editor during a frame.
#[derive(Default)]
pub(crate) struct Edit {
    pub(crate) changed: bool,
    pub(super) caret: Option<egui::Pos2>,
    pub(super) request: Option<Operation>,
    pub(super) menu_action: Option<EditorMenuAction>,
    /// What was clicked in the gutter, on a line of the real text.
    pub(crate) gutter: Option<gutter::Event>,
    /// The primary selection after the text edit ran: anchor and head.
    pub(super) selection: Option<(usize, usize)>,
    /// A fold's marker was clicked: the fold to open.
    pub(crate) unfold: Option<usize>,
    pub(super) fold_command: Option<FoldCommand>,
    /// The text edit's changes of its text, in order.
    pub(super) changes: Vec<crate::folding::Change>,
    /// The width of the longest line.
    pub(crate) width: f32,
    pub(crate) response: Option<egui::Response>,
}

impl Edit {
    /// Whether something was done in the view that is for the app to act on.
    pub(super) fn asks(&self) -> bool {
        self.changed
            || self.request.is_some()
            || self.menu_action.is_some()
            || self.gutter.is_some()
            || self.unfold.is_some()
            || self.fold_command.is_some()
    }
}

impl EditorView<'_> {
    fn gutter_columns(&self) -> Columns {
        let numbers = match self.look.margin {
            Margin::Numbers => true,
            Margin::Marks => false,
            Margin::Beside(columns, _) => return columns.clone(),
        };
        let mut columns = vec![line_column(numbers, self.look.font.size)];
        // Without numbers there is room for the buttons beside the breakpoints.
        if numbers && self.marks.iter().any(|mark| mark.place == Place::Button) {
            columns.push(Column::Buttons);
        }
        columns.push(Column::Folds);
        let columns = Columns::new(Side::Left, columns);
        if self.blame.is_some() {
            columns.with_annotations(BLAME_WIDTH)
        } else {
            columns
        }
    }

    /// Draws the tab. While something is folded, the text edit gets the display text in
    /// the tab's place, and its edit is carried over to the real text afterwards.
    pub(super) fn show_folded(&self, ui: &mut Ui, tab: &mut Document, carets: &mut Carets) -> Edit {
        let ctx = ui.ctx().clone();
        // Whatever changed the text since the frame began (a completion, a code action)
        // must not leave the display text behind: its edit would land in the wrong place.
        refresh_folds(&ctx, self.id, tab);
        // Cache only real coordinates, before swapping in the projected text.
        let cursor_line = (!self.indented).then(|| tab.cursor_position().line);
        let Some(display) = tab.view.folds.display_text().map(str::to_owned) else {
            return self.show(ui, tab, carets, cursor_line, None);
        };
        let mut view = std::mem::take(&mut tab.view.folds);
        let real = std::mem::replace(&mut tab.text, display);
        let cursor = tab.view.cursor;
        let selection = editor_selection(&ctx, self.id, &view);
        tab.view.cursor = view.to_display(cursor);
        let Some(projection) = view.projection() else {
            unreachable!("the display text came from it");
        };
        let mut edit = self.show(
            ui,
            tab,
            carets,
            cursor_line,
            Some(Folded {
                projection,
                real: &real,
            }),
        );
        edit.gutter = edit
            .gutter
            .map(|event| event.map_line(|line| projection.real_line(line)));
        let shown = std::mem::replace(&mut tab.text, real);
        let widget = (tab.view.cursor, edit.selection);
        let settled = view.settle(&mut tab.text, &edit.changes, &shown);
        let unfolded = matches!(settled, Settled::Unfolded { .. });
        let to_real = |display: usize| match &settled {
            Settled::Edited(held) => held.to_real(display),
            _ => view.to_real(display),
        };
        if let Settled::Unfolded { edited, at } = settled {
            // The change is dropped; the cursor stays where it was, or where the dropped
            // change was when earlier ones went through.
            if edited {
                tab.view.cursor = at;
                edit.selection = Some((at, at));
            } else {
                tab.view.cursor = cursor;
                edit.selection = selection;
            }
            edit.changed = edited || self.indented;
            ui.ctx().request_repaint();
        } else {
            tab.view.cursor = to_real(widget.0);
            edit.selection = widget.1.map(|(anchor, head)| match &settled {
                Settled::Edited(held) => held.selection_to_real(anchor, head),
                _ => view.selection_to_real(anchor, head),
            });
        }
        let restore = if unfolded {
            edit.selection.or(Some((cursor, cursor)))
        } else {
            edit.selection
                .filter(|_| matches!(settled, Settled::Edited(_)))
        };
        tab.view.folds = view;
        if let Some((anchor, head)) = restore {
            set_editor_selection(&ctx, self.id, &tab.view.folds, anchor, head);
        }
        edit
    }

    /// Scrolls so that the row at `at` comes to the middle.
    fn center_row(&self, ui: &Ui, at: egui::Pos2) {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(at, egui::vec2(1.0, self.look.row_height)),
            Some(egui::Align::Center),
        );
    }

    /// The markers `… N linii` of the folds, on the lines they fold; the fold whose marker
    /// was clicked.
    fn paint_badges(
        &self,
        ui: &Ui,
        output: &crate::text_edit::TextEditOutput,
        projection: &Projection,
        rows: &LineRows,
    ) -> Option<usize> {
        let mut clicked = None;
        // Cursor lookup scans the galley from the first row. Skip offscreen folds
        // before that lookup, using the same wrapped lines as the gutter.
        let clip = ui.clip_rect();
        let top = output.galley_pos.y;
        let visible = rows.visible(clip.top() - top, clip.bottom() - top);
        for badge in projection.badges() {
            if !visible.contains(&badge.line) {
                continue;
            }
            let caret = output
                .galley
                .pos_from_cursor(CCursor::new(badge.at))
                .translate(output.galley_pos.to_vec2());
            let label = self.badge_galley(ui, badge.hidden);
            let mut size = egui::vec2(
                label.size().x + BADGE_PADDING * 2.0 - 4.0,
                self.look.row_height - 4.0,
            );
            let left = match badge.kind {
                // The layout left a gap before the closing bracket; the marker fills it.
                Kind::Closed => caret.left() - label.size().x - BADGE_PADDING * 2.0 + 2.0,
                Kind::Plain => caret.left() + 8.0,
                // The whole line is the marker.
                Kind::Lines => {
                    size.x = clip.width();
                    clip.left()
                }
            };
            let rect = egui::Rect::from_min_size(egui::pos2(left, caret.top() + 2.0), size);
            let inside = match badge.kind {
                Kind::Lines => output.galley_pos.x.max(clip.left()),
                Kind::Closed | Kind::Plain => rect.left() + BADGE_PADDING - 2.0,
            };
            let response = ui.interact(
                rect,
                egui::Id::unique((self.id, "fold-badge", badge.fold)),
                egui::Sense::click(),
            );
            let fill = if response.hovered() {
                pal().soft_line.gamma_multiply(1.6)
            } else {
                pal().soft_line
            };
            // What is behind whole lines reaches further than the text and is drawn with it.
            if badge.kind != Kind::Lines {
                ui.painter().rect_filled(rect, 3.0, fill);
            }
            let ink = if badge.kind == Kind::Lines && response.hovered() {
                pal().ink
            } else {
                pal().muted
            };
            ui.painter().galley(
                egui::pos2(inside, rect.center().y - label.size().y / 2.0),
                label,
                ink,
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                clicked = Some(badge.fold);
            }
        }
        clicked
    }

    /// The gutter beside the laid-out text, and the decorations behind it, in the place
    /// reserved for them as `band`; what was clicked, on a line of the shown text.
    fn paint_gutter(
        &self,
        ui: &mut Ui,
        columns: &Columns,
        (origin, [band, words]): (egui::Pos2, [egui::layers::ShapeIdx; 2]),
        output: &crate::text_edit::TextEditOutput,
        rows: &LineRows,
        (active_line, fold): (usize, Option<Folded<'_>>),
    ) -> Option<gutter::Event> {
        let mut style = crate::gutter::style(self.look.font.clone(), self.look.row_height);
        let mut beside = None;
        let mut rect = egui::Rect::from_min_size(
            origin,
            egui::vec2(columns.width(), output.galley.size().y + 8.0),
        );
        let mut lines = egui::Rangef::new(rect.left(), ui.clip_rect().right());
        if let Margin::Beside(_, place) = self.look.margin {
            style.colors.separator = Color32::TRANSPARENT;
            rect = place;
            lines = place.union(ui.clip_rect()).x_range();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place));
            child.set_clip_rect(place);
            beside = Some(child);
        }
        let area = gutter::TextArea {
            galley: &output.galley,
            origin: output.galley_pos,
            rows,
            band: lines,
        };
        let current_line = self.look.current_line.then_some(Decoration {
            extent: Extent::Line(active_line),
            fill: Fill::CurrentLine,
        });
        let (inside, across): (Vec<_>, Vec<_>) = current_line
            .iter()
            .chain(self.look.decorations)
            .partition(|decoration| matches!(decoration.extent, Extent::Text(_)));
        let shape = |decorations: Vec<&Decoration>| -> egui::Shape {
            let mut shapes = decorations.iter().map(|one| one.shape(&style, &area));
            match (shapes.next(), shapes.next()) {
                (Some(only), None) => only,
                (first, second) => {
                    egui::Shape::Vec(first.into_iter().chain(second).chain(shapes).collect())
                }
            }
        };
        let clip = ui.clip_rect();
        let wide = egui::Rect::from_x_y_ranges(lines, clip.y_range());
        let mut painter = ui.painter().clone();
        painter.set_clip_rect(wide);
        painter.set(band, shape(across));
        ui.painter().set(words, shape(inside));
        if self.scroll == Scroll::Line {
            let top = output.galley_pos.y + rows.span(active_line).0;
            self.center_row(ui, egui::pos2(output.galley_pos.x, top));
        }
        Gutter {
            id: self.id,
            columns,
            style: &style,
            marks: self.marks,
            lines: &TabLines {
                fold: fold.map(|fold| fold.projection),
                blocks: self.blocks,
                blame: self.blame.and_then(|column| column.lines),
            },
            caret: if self.access == Access::Read {
                CaretLine::None
            } else if let Some(block) = &self.look.block {
                CaretLine::Within(active_line, *block.start(), *block.end())
            } else if self.look.current_line {
                CaretLine::Barred(active_line)
            } else {
                CaretLine::Plain(active_line)
            },
            rows,
            text_top: output.galley_pos.y,
        }
        .show(beside.as_mut().unwrap_or(ui), rect)
    }

    /// Takes the caret and selection from the text edit, and draws the suggestion after
    /// a visible caret.
    fn follow_caret(
        &self,
        ui: &Ui,
        output: &crate::text_edit::TextEditOutput,
        tab: &mut Document,
        edit: &mut Edit,
    ) {
        let Some(cursor) = output.cursor_range else {
            return;
        };
        tab.view.cursor = cursor.primary.index.0;
        edit.selection = Some((cursor.secondary.index.0, tab.view.cursor));
        let scene = output
            .galley
            .pos_from_cursor(cursor.primary)
            .translate(output.galley_pos.to_vec2());
        if ui.clip_rect().intersects(scene.expand(1.0)) {
            edit.caret = Some(scene.left_bottom());
            if let Some(ghost) = self.ghost.filter(|_| output.response.has_focus()) {
                self.paint_ghost(ui, ghost, scene, output.galley_pos.x);
            }
        }
    }

    /// Draws a suggestion in gray: its first line after the caret, the others on the rows
    /// below, over the code there, which a backdrop hides while the suggestion shows.
    fn paint_ghost(&self, ui: &Ui, ghost: &str, caret: egui::Rect, text_left: f32) {
        let painter = ui.painter();
        let color = pal().muted.gamma_multiply(0.85);
        for (row, line) in ghost.split('\n').enumerate() {
            let left = if row == 0 { caret.left() } else { text_left };
            #[expect(
                clippy::cast_precision_loss,
                reason = "a suggestion has at most a few lines"
            )]
            let top = caret.top() + self.look.row_height * row as f32;
            let galley = painter.layout_no_wrap(line.to_owned(), self.look.font.clone(), color);
            if row > 0 {
                let backdrop = egui::Rect::from_min_size(
                    egui::pos2(left, top),
                    egui::vec2(
                        (ui.clip_rect().right() - left).max(galley.size().x),
                        self.look.row_height,
                    ),
                );
                painter.rect_filled(backdrop, 0.0, pal().base);
            }
            let y = top + (self.look.row_height - galley.size().y) / 2.0;
            painter.galley(egui::pos2(left, y), galley, color);
        }
    }

    /// Writes the values of the debugger after the ends of their lines.
    fn paint_notes(&self, ui: &Ui, output: &crate::text_edit::TextEditOutput, rows: &LineRows) {
        if self.notes.is_empty() {
            return;
        }
        let clip = ui.clip_rect();
        let top = output.galley_pos.y;
        let visible = rows.visible(clip.top() - top, clip.bottom() - top);
        let text = output.galley.text();
        let mut ends = Vec::new();
        let mut at = 0;
        for line in text.split('\n') {
            at += line.chars().count();
            ends.push(at);
            at += 1;
        }
        for (line, note) in self.notes.iter().filter(|(line, _)| visible.contains(line)) {
            let Some(end) = ends.get(*line) else {
                continue;
            };
            let end = output.galley.pos_from_cursor(CCursor::new(*end));
            let end = end.translate(output.galley_pos.to_vec2());
            let font = FontId::monospace(self.look.font.size - 1.0);
            let note = ui.painter().layout_no_wrap(note.clone(), font, pal().muted);
            let y = end.center().y - note.size().y / 2.0;
            let at = egui::pos2(end.right() + NOTE_GAP, y);
            ui.painter().galley(at, note, pal().muted);
        }
    }

    /// Puts the caret at `target` and scrolls it into view.
    fn move_caret(&self, ui: &Ui, output: &crate::text_edit::TextEditOutput, target: usize) {
        let mut state =
            crate::text_edit::TextEditState::load(ui.ctx(), self.id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(target))));
        state.store(ui.ctx(), self.id);
        let caret = output
            .galley
            .pos_from_cursor(CCursor::new(target))
            .translate(output.galley_pos.to_vec2());
        ui.scroll_to_rect(caret.expand2(egui::vec2(0.0, self.look.row_height)), None);
        ui.ctx().request_repaint();
    }

    /// Outlines the bracket at the caret and the one it pairs with; the pair, if any.
    fn paint_brackets(
        ui: &Ui,
        output: &crate::text_edit::TextEditOutput,
        highlight: Option<&mut Highlight>,
    ) -> Option<crate::brackets::Pair> {
        let cursor = output.cursor_range.filter(|cursor| {
            output.response.has_focus() && cursor.primary.index == cursor.secondary.index
        })?;
        let pair = highlight?.bracket_pair(cursor.primary.index.0)?;
        for offset in [pair.at, pair.mate] {
            let at = output.galley.layout_from_cursor(CCursor {
                index: CharIndex(offset),
                prefer_next_row: true,
            });
            let Some(row) = output.galley.rows.get(at.row) else {
                continue;
            };
            let area = egui::Rect::from_min_max(
                egui::pos2(
                    output.galley_pos.x + row.x_offset(at.column),
                    output.galley_pos.y + row.rect().top(),
                ),
                egui::pos2(
                    output.galley_pos.x + row.x_offset(at.column.saturating_add(1)),
                    output.galley_pos.y + row.rect().bottom(),
                ),
            );
            if ui.clip_rect().intersects(area) {
                ui.painter()
                    .rect_filled(area, 2.0, pal().accent.gamma_multiply(0.22));
                ui.painter().rect_stroke(
                    area,
                    2.0,
                    Stroke::new(1.0_f32, pal().accent.gamma_multiply(0.8)),
                    egui::StrokeKind::Inside,
                );
            }
        }
        Some(pair)
    }

    fn badge_galley(&self, ui: &Ui, hidden: usize) -> Arc<egui::Galley> {
        ui.fonts_mut(|fonts| {
            fonts.layout_no_wrap(
                lines_label(hidden),
                FontId::proportional(self.look.font.size * 0.8),
                pal().muted,
            )
        })
    }

    /// Where the layout leaves room for the marker of each closed fold.
    fn badge_gaps(&self, ui: &Ui, projection: Option<&Projection>) -> Vec<(usize, f32)> {
        projection.map_or_else(Vec::new, |projection| {
            let mut widths = std::collections::BTreeMap::new();
            projection
                .badges()
                .iter()
                .filter(|badge| badge.kind == Kind::Closed)
                .map(|badge| {
                    let width = *widths
                        .entry(badge.hidden)
                        .or_insert_with(|| self.badge_galley(ui, badge.hidden).size().x);
                    (badge.at, width + BADGE_PADDING * 2.0)
                })
                .collect()
        })
    }

    /// What the text edit asks about pointer gestures, extra carets and Enter.
    fn pointer<'a>(
        &self,
        ui: &Ui,
        path: &Path,
        carets: &'a mut Carets,
        fold: Option<Folded<'a>>,
    ) -> crate::carets::Pointer<'a> {
        crate::carets::Pointer {
            fold: fold.map(|fold| (fold.projection, fold.real)),
            carets,
            mac: ui.ctx().os() == egui::os::OperatingSystem::Mac,
            row_height: self.look.row_height,
            char_width: ui.fonts_mut(|fonts| fonts.glyph_width(&self.look.font, ' ')),
            php: self.access != Access::Read && crate::phpdoc::is_php(path),
            expanded: std::cell::Cell::default(),
        }
    }

    fn show(
        &self,
        ui: &mut Ui,
        tab: &mut Document,
        carets: &mut Carets,
        cursor_line: Option<usize>,
        fold: Option<Folded<'_>>,
    ) -> Edit {
        let row_height = self.look.row_height;
        let width = ui.available_width();
        // The gutter is as tall as the text, which is known only once the text is laid out.
        let gutter_origin = ui.cursor().min;
        let columns = self.gutter_columns();
        let margin = match self.look.margin {
            Margin::Beside(..) => 0.0,
            Margin::Numbers | Margin::Marks => columns.width(),
        };
        ui.add_space(margin);
        let behind = [(); 2].map(|()| ui.painter().add(egui::Shape::Noop));
        ui.add_space(2.0);
        let highlight = &mut tab.view.highlight;
        let gaps = self.badge_gaps(ui, fold.map(|fold| fold.projection));
        let source = Source {
            syntax: self.syntax,
            syntax_set: self.syntax_set,
            theme: self.theme,
            font: &self.look.font,
            row_height,
            gaps: &gaps,
            wrap: f32::INFINITY,
        };
        let wrap = self.look.wrap;
        let mut layout = |ui: &Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
            let source = Source {
                wrap: if wrap { wrap_width } else { f32::INFINITY },
                ..source
            };
            highlight
                .get_or_insert_with(Highlight::default)
                .galley(ui, text.as_str(), &source)
        };
        let mut pointer = self.pointer(ui, &tab.relative, carets, fold);
        let selection = widget_selection(ui.ctx(), self.id);
        let mut recorder = if self.access == Access::Read {
            crate::foldview::Recorder::read_only(&mut tab.text)
        } else {
            crate::foldview::Recorder::new(&mut tab.text, selection)
        };
        let output = crate::text_edit::TextEdit::multiline(&mut recorder)
            .id(self.id)
            .code_editor()
            .desired_rows(1)
            .desired_width((width - margin - 3.0).max(100.0))
            .font(self.look.font.clone())
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
            .layouter(&mut layout)
            .extension(&mut pointer)
            .show(ui);
        let changes = recorder.into_changes();
        if self.access == Access::Front {
            Layout::of(&output).store(ui.ctx());
        }
        if self.look.blanks {
            paint_blanks(ui.painter(), &output.galley, output.galley_pos);
        }
        if let Some(before) = pointer.expanded.take() {
            tab.undo.checkpoint(&before);
        }
        let reveal = (self.scroll == Scroll::Caret).then_some(row_height);
        let real = fold.map_or(tab.text.as_str(), |fold| fold.real);
        follow_carets(
            ui,
            carets,
            &output,
            (fold.map(|fold| fold.projection), real),
            reveal,
        );
        // A widget edit precedes the revision bump. Measure the temporary text only
        // in that frame and never store its display coordinates in the document.
        let active_line = cursor_line
            .filter(|_| !output.response.changed())
            .map_or_else(
                || language::position(&tab.text, tab.view.cursor).line,
                |line| DisplayLines(fold.map(|f| f.projection)).display(line),
            );
        let rows = LineRows::new(&output.galley, row_height);
        let gutter = self.paint_gutter(
            ui,
            &columns,
            (gutter_origin, behind),
            &output,
            &rows,
            (active_line, fold),
        );
        let mut edit = Edit {
            changed: output.response.changed() || self.indented,
            gutter,
            unfold: fold.and_then(|fold| self.paint_badges(ui, &output, fold.projection, &rows)),
            changes,
            width: output.galley.size().x,
            response: Some(output.response.response.clone()),
            ..Edit::default()
        };
        self.follow_caret(ui, &output, tab, &mut edit);
        if !edit.changed {
            self.paint_notes(ui, &output, &rows);
        }
        let pair = Self::paint_brackets(ui, &output, tab.view.highlight.as_mut());
        if let Some(target) = pair
            .filter(|_| self.jump_bracket && !carets.is_multi())
            .map(bracket_target)
        {
            App::take_bracket_jump(ui.ctx());
            tab.view.cursor = target;
            edit.selection = Some((target, target));
            self.move_caret(ui, &output, target);
        }
        if !edit.changed {
            paint_diagnostics(
                ui,
                &output,
                self.diagnostics,
                fold.map(|fold| fold.projection),
            );
        }
        if matches!(self.access, Access::Front | Access::Beside) {
            self.take_requests(ui, &output, carets, &mut edit);
        }
        edit
    }

    /// What a click with the command key and the context menu ask for.
    fn take_requests(
        &self,
        ui: &Ui,
        output: &crate::text_edit::TextEditOutput,
        carets: &Carets,
        edit: &mut Edit,
    ) {
        let modifiers = ui.input(|input| input.modifiers);
        if !edit.changed
            && !carets.is_multi()
            && !modifiers.alt
            && modifiers.command
            && output.response.clicked()
        {
            edit.request = Some(Operation::References);
        }
        menu::context(&output.response).show(|ui| editor_menu(ui, self.menu, edit));
    }
}

/// Where the caret goes to reach the other bracket of `pair`: after a closing bracket,
/// before an opening one, so that asking again goes back.
pub(super) fn bracket_target(pair: crate::brackets::Pair) -> usize {
    if pair.mate > pair.at {
        pair.mate + 1
    } else {
        pair.mate
    }
}

pub(super) struct DiagnosticMark {
    pub(super) range: std::ops::Range<usize>,
    pub(super) label: String,
    pub(super) color: Color32,
}

pub(super) fn diagnostic_lines(text: &str) -> Vec<(usize, &str)> {
    let mut start = 0;
    text.split('\n')
        .map(|line| {
            let entry = (start, line);
            start += line.chars().count() + 1;
            entry
        })
        .collect()
}

impl DiagnosticMark {
    pub(super) fn from_diagnostic(
        diagnostic: crate::diagnostics::Diagnostic<'_>,
        lines: &[(usize, &str)],
    ) -> Option<Self> {
        let range = diagnostic.range()?;
        let offset = |position: language::Position| {
            let &(start, line) = lines.get(position.line)?;
            Some(
                start
                    + language::offset(
                        line,
                        language::Position {
                            line: 0,
                            character: position.character,
                        },
                    ),
            )
        };
        let start = offset(range.start)?;
        let end = offset(range.end)?;
        if end < start {
            return None;
        }
        let color = match diagnostic.value["severity"].as_u64() {
            Some(1) | None => pal().error,
            Some(2) => pal().amber,
            _ => pal().accent,
        };
        Some(Self {
            range: start..end,
            label: diagnostic.label(),
            color,
        })
    }
}

/// Draw diagnostics over the laid-out buffer without taking input from the text widget.
pub(super) fn paint_diagnostics(
    ui: &Ui,
    output: &crate::text_edit::TextEditOutput,
    diagnostics: &[DiagnosticMark],
    fold: Option<&Projection>,
) {
    if diagnostics.is_empty() || output.galley.rows.is_empty() {
        return;
    }
    let mut hovered = Vec::new();
    let pointer = output.response.hover_pos();
    for diagnostic in diagnostics {
        let project = |offset| fold.map_or(offset, |projection| projection.to_display(offset));
        let start = project(diagnostic.range.start);
        let end = project(diagnostic.range.end);
        if start == end && !diagnostic.range.is_empty() {
            continue;
        }
        let first = output.galley.layout_from_cursor(CCursor {
            index: CharIndex(start),
            prefer_next_row: true,
        });
        let last = output.galley.layout_from_cursor(CCursor {
            index: CharIndex(end),
            prefer_next_row: start == end,
        });
        if first.row > last.row {
            continue;
        }
        let mut hit = false;
        for row_index in first.row..=last.row {
            let row = &output.galley.rows[row_index];
            let left_column = if row_index == first.row {
                first.column
            } else {
                CharIndex::ZERO
            };
            let right_column = if row_index == last.row {
                last.column
            } else {
                CharIndex(row.glyphs.len())
            };
            // A range ending at the start of the next row does not cover that row.
            if left_column == right_column && first.row != last.row {
                continue;
            }
            let left = output.galley_pos.x + row.x_offset(left_column);
            let right = (output.galley_pos.x + row.x_offset(right_column)).max(left + 3.0);
            let area = egui::Rect::from_min_max(
                egui::pos2(left, output.galley_pos.y + row.rect().top()),
                egui::pos2(right, output.galley_pos.y + row.rect().bottom()),
            );
            if ui.clip_rect().intersects(area) {
                let y = area.bottom() - 1.0;
                ui.painter()
                    .hline(area.x_range(), y, Stroke::new(1.0_f32, diagnostic.color));
                hit |= pointer.is_some_and(|pointer| area.contains(pointer));
            }
        }
        if hit {
            hovered.push(diagnostic.label.as_str());
        }
    }
    if !hovered.is_empty() {
        output
            .response
            .response
            .clone()
            .on_hover_text(hovered.join("\n"));
    }
}

/// The editor's context menu for language, folding, agent and file actions. The call
/// hierarchy is left out where a trace cannot work.
pub(super) fn editor_menu(ui: &mut Ui, menu: Menu, edit: &mut Edit) {
    for (operation, title) in [
        (Operation::Complete, t!("editor.menu.completions")),
        (Operation::References, t!("editor.menu.usages")),
        (Operation::Definition, t!("editor.menu.definition")),
        (Operation::Implementation, t!("editor.menu.implementation")),
        (Operation::Hover, t!("editor.menu.hover")),
        (Operation::CallHierarchy, t!("editor.menu.call_hierarchy")),
        (Operation::CodeActions, t!("editor.menu.quick_fixes")),
        (Operation::Format, t!("editor.menu.format")),
    ] {
        if operation == Operation::CallHierarchy && !menu.trace {
            continue;
        }
        if menu::item(ui, title).clicked() {
            edit.request = Some(operation);
            ui.close();
        }
    }
    if menu.folds {
        menu::separator(ui);
        for (command, title) in [
            (FoldCommand::Collapse, "editor.menu.fold.collapse"),
            (FoldCommand::Expand, "editor.menu.fold.expand"),
            (FoldCommand::CollapseAll, "editor.menu.fold.collapse_all"),
            (FoldCommand::ExpandAll, "editor.menu.fold.expand_all"),
        ] {
            if menu::item(ui, t!(title)).clicked() {
                edit.fold_command = Some(command);
                ui.close();
            }
        }
    }
    if menu.service == Some("http") {
        menu::separator(ui);
        for (action, title) in [
            (EditorMenuAction::RunRequest, t!("editor.menu.http.run")),
            (EditorMenuAction::RunAll, t!("http.bar.run_all")),
            (EditorMenuAction::CopyCurl, t!("editor.menu.http.copy_curl")),
            (EditorMenuAction::ClearCookies, t!("http.cookies.clear")),
            (EditorMenuAction::History, t!("http.history.open")),
            (EditorMenuAction::ClearHistory, t!("http.history.clear")),
            (EditorMenuAction::GetToken, t!("http.menu.get_token")),
            (
                EditorMenuAction::RefreshToken,
                t!("http.menu.refresh_token"),
            ),
        ] {
            if menu::item(ui, title).clicked() {
                edit.menu_action = Some(action);
                ui.close();
            }
        }
    }
    menu::separator(ui);
    if menu.service.is_some() && menu.folds {
        for (action, title) in [
            (EditorMenuAction::SaveCopy, t!("query_file.copy")),
            (EditorMenuAction::OpenQuery, t!("query_file.open")),
        ] {
            if menu::item(ui, title).clicked() {
                edit.menu_action = Some(action);
                ui.close();
            }
        }
    }
    for (action, title) in [
        (
            EditorMenuAction::InlineAgent,
            t!("editor.menu.inline_agent"),
        ),
        (EditorMenuAction::Save, t!("editor.menu.save_file")),
        (EditorMenuAction::Reload, t!("editor.menu.reload_file")),
    ] {
        if menu::item(ui, title).clicked() {
            edit.menu_action = Some(action);
            ui.close();
        }
    }
}

/// After the text edit ran: a plain click leaves one caret, Alt shows the column cursor,
/// and `reveal` (a row height) scrolls to the primary caret.
pub(super) fn follow_carets(
    ui: &Ui,
    carets: &mut Carets,
    output: &crate::text_edit::TextEditOutput,
    (fold, text): (Option<&Projection>, &str),
    reveal: Option<f32>,
) {
    if let Some(range) = output.cursor_range {
        let (anchor, head) = (range.secondary.index.0, range.primary.index.0);
        let (anchor, head) = fold.map_or((anchor, head), |projection| {
            projection.selection_to_real(anchor, head)
        });
        if carets.is_multi()
            && !carets.dragging()
            && carets
                .primary()
                .is_some_and(|primary| (primary.anchor, primary.head) != (anchor, head))
        {
            carets.sync(anchor, head);
        }
    }
    if !ui.input(|input| input.pointer.any_down()) {
        carets.end_gesture();
    }
    let modifiers = ui.input(|input| input.modifiers);
    if output.response.hovered() && ((modifiers.alt && !modifiers.shift) || carets.column) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    if let (Some(primary), Some(row_height)) = (carets.primary(), reveal) {
        let place = output
            .galley
            .pos_from_cursor(CCursor::new(fold.map_or(primary.head, |projection| {
                projection.to_display(primary.head)
            })))
            .translate(output.galley_pos.to_vec2());
        ui.scroll_to_rect(place.expand(row_height), None);
    }
    carets.saw(text);
}

/// Lines of the real text and of the display text, which leaves out the folded ones.
pub(super) struct DisplayLines<'a>(pub(super) Option<&'a Projection>);

impl DisplayLines<'_> {
    /// The display line of a real one; a hidden line gives its fold's header.
    pub(super) fn display(&self, line: usize) -> usize {
        self.0
            .map_or(line, |projection| projection.display_line(line))
    }

    /// The display line of a real one, unless the line is hidden.
    pub(super) fn visible(&self, line: usize) -> Option<usize> {
        let shown = self.display(line);
        (self.real(shown) == line).then_some(shown)
    }

    pub(super) fn real(&self, line: usize) -> usize {
        self.0.map_or(line, |projection| projection.real_line(line))
    }

    pub(super) fn count(&self) -> Option<usize> {
        self.0.map(Projection::line_count)
    }
}
