//! The rows of a diff: hunk headers, numbered lines inline, and the two halves side by side.

use super::model::{Cell, Kind, Row, Shown};
use super::{
    Built, Caps, Colors, Entry, Event, Layout, Line, Move, ROW, State, double_chevron, enter_arrow,
    pull_arrow,
};
use crate::button::{ActionButton, focus_ring};
use crate::empty_state::EmptyState;
use crate::git::Diff;
use crate::theme::text;
use crate::theme::{control, radius};
use crate::ui::menu_icons::MenuIcon;
use crate::{Color32, FontId, Stroke, Ui, pal};
use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Rect, Sense, pos2, vec2};
use std::collections::HashSet;

/// Width of the line numbers and the sign before the text, inline.
const INLINE_TEXT: f32 = 104.0;
/// The same for one half of a side-by-side diff: the line numbers and the arrow in the middle
/// take this much of it, and the text a margin more.
const SPLIT_TEXT: f32 = 70.0;
/// Where the numbers and the arrow sit around the middle of a side-by-side diff.
const LEFT_NUMBER: f32 = -26.0;
const RIGHT_NUMBER: f32 = 52.0;
const LEFT_TEXT_END: f32 = -54.0;
const RIGHT_TEXT: f32 = 64.0;

/// What the painters of the rows share.
struct Paint<'a> {
    colors: Colors,
    show_chars: bool,
    char_width: f32,
    h_offset: f32,
    caps: Caps,
    state_look: super::Look,
    diff_serial: u64,
    shown: &'a [Shown],
    /// The hunk of the change the person jumped to.
    current: Option<usize>,
    selected: Option<&'a HashSet<Line>>,
    moves: Option<Move>,
    /// A comparison: numbers and the move arrow in the middle, changed lines tinted as such.
    gutter: bool,
    pairs: &'a [Vec<(Cell, Cell)>],
}

/// The rows of a diff for a view that lays them out itself, with something between them.
pub(crate) struct Rows<'a>(Paint<'a>);

impl<'a> Rows<'a> {
    pub(crate) fn new(shown: &'a [Shown], pairs: &'a [Vec<(Cell, Cell)>], h_offset: f32) -> Self {
        Self(Paint {
            colors: Colors::changes(),
            show_chars: false,
            char_width: 0.0,
            h_offset,
            caps: Caps::default(),
            state_look: super::Look::default(),
            diff_serial: 0,
            shown,
            current: None,
            selected: None,
            moves: None,
            gutter: false,
            pairs,
        })
    }

    /// Paints a row, by its hunk and its place there: one line, or a pair of them where there are
    /// pairs.
    pub(crate) fn paint(&self, ui: &Ui, rect: Rect, at: (usize, usize)) {
        if self.0.pairs.is_empty() {
            inline_row(ui, rect, &self.0, at, None, &mut Vec::new());
        } else {
            plain_pair_row(ui, rect, &self.0, at);
        }
    }
}

pub(super) fn body(
    ui: &mut Ui,
    state: &mut State,
    diff: &Diff,
    caps: Caps,
    events: &mut Vec<Event>,
) {
    let Some(built) = state.built.take() else {
        return;
    };
    let font = FontId::monospace(text::CODE);
    let char_width = ui
        .painter()
        .layout_no_wrap("0".into(), font, pal().ink)
        .size()
        .x;
    if built.entries.is_empty() {
        EmptyState::new(MenuIcon::GitCompare, t!("git.diff.empty")).show(ui);
        state.built = Some(built);
        return;
    }
    let area = ui.available_rect_before_wrap();
    let split = state.look.layout == Layout::Split;
    let gutter =
        caps.move_changes.is_some() || diff.sides.as_ref().is_some_and(|sides| !sides.1.is_empty());
    let text_width = if split {
        area.width() / 2.0 - if gutter { SPLIT_TEXT } else { 64.0 }
    } else {
        area.width() - INLINE_TEXT
    };
    let reach = (built.widest as f32 * char_width - text_width + 40.0).max(0.0);
    if ui.rect_contains_pointer(area) {
        let delta = ui.input(|input| input.smooth_scroll_delta.x);
        state.h_offset = (state.h_offset - delta).clamp(0.0, reach);
    }
    state.h_offset = state.h_offset.min(reach);
    let paint = Paint {
        colors: if gutter && split {
            Colors::moves()
        } else {
            Colors::changes()
        },
        gutter,
        show_chars: state.look.show_chars,
        char_width,
        h_offset: state.h_offset,
        caps,
        state_look: state.look,
        diff_serial: diff.serial,
        shown: &built.shown,
        current: built.changes.get(state.current).copied(),
        selected: Some(&state.selected),
        moves: caps.move_changes,
        pairs: &built.pairs,
    };
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("diff-view", diff.serial))
        .auto_shrink([false, false]);
    if let Some(change) = state.jump.take()
        && let Some(hunk) = built.changes.get(change)
    {
        // Never past the end of the list: a change near the end cannot reach the top.
        let furthest = (built.entries.len() as f32 * ROW - ui.available_height()).max(0.0);
        scroll = scroll.vertical_scroll_offset((built.headers[*hunk] as f32 * ROW).min(furthest));
    }
    let mut toggled = None;
    let mut expanded = None;
    let mut picked: Option<(usize, bool)> = None;
    let mut seen = 0..0;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        scroll.show_rows(ui, ROW, built.entries.len(), |ui, rows| {
            seen = rows.clone();
            for index in rows {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                match &built.entries[index] {
                    Entry::Hunk(hunk) => {
                        let folded = state.folded.contains(hunk);
                        if let Some(click) =
                            hunk_header(ui, rect, &paint, *hunk, folded, false, events)
                        {
                            toggled = Some(click);
                        }
                    }
                    Entry::Whitespace(hunk) => {
                        if hunk_header(ui, rect, &paint, *hunk, false, true, events).is_some() {
                            expanded = Some(*hunk);
                        }
                    }
                    Entry::Line(hunk, row) => {
                        let at = (*hunk, *row);
                        picked = pick_row(ui, rect, &paint, &entry_lines(&built, index))
                            .map(|shift| (index, shift))
                            .or(picked);
                        let block = inline_block(&built.shown[*hunk].rows, at);
                        inline_row(ui, rect, &paint, at, block, events);
                    }
                    Entry::Pair(hunk, pair) => {
                        let at = (*hunk, *pair);
                        picked = pick_row(ui, rect, &paint, &entry_lines(&built, index))
                            .map(|shift| (index, shift))
                            .or(picked);
                        let block = pair_block(&built.pairs[*hunk], at);
                        pair_row(ui, rect, &paint, at, block, events);
                    }
                    Entry::File(file) => file_row(ui, rect, diff, *file),
                    Entry::Binary => {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            t!("diff.binary"),
                            FontId::proportional(text::BODY),
                            pal().muted,
                        );
                    }
                }
                mark_current(ui, rect, &paint, &built.entries[index]);
            }
        });
    });
    state.visible = seen;
    state.built = Some(built);
    apply_clicks(state, toggled, expanded, picked);
}

/// Do what the clicks on the rows asked: fold, show a whitespace-only hunk, pick lines.
fn apply_clicks(
    state: &mut State,
    toggled: Option<usize>,
    expanded: Option<usize>,
    picked: Option<(usize, bool)>,
) {
    if let Some(hunk) = toggled
        && !state.folded.remove(&hunk)
    {
        state.folded.insert(hunk);
        state.revision += 1;
    } else if toggled.is_some() {
        state.revision += 1;
    }
    if let Some(hunk) = expanded {
        state.expanded.insert(hunk);
        state.revision += 1;
    }
    if let Some((index, range)) = picked
        && let Some(built) = state.built.take()
    {
        select(state, &built, index, range);
        state.built = Some(built);
    }
}

impl Move {
    fn icon(self) -> MenuIcon {
        match self {
            Self::ToWork { .. } => MenuIcon::PullLeft,
            Self::Apply => MenuIcon::Enter,
        }
    }

    fn hunk_label(self) -> String {
        match self {
            Self::ToWork { .. } => t!("diff.move_hunk"),
            Self::Apply => t!("diff.apply_hunk"),
        }
        .into_owned()
    }
}

/// The lines of the change an inline row starts, when it starts one.
fn inline_block(rows: &[Row], (hunk, row): (usize, usize)) -> Option<Vec<Line>> {
    let starts =
        rows[row].kind != Kind::Context && (row == 0 || rows[row - 1].kind == Kind::Context);
    starts.then(|| {
        rows[row..]
            .iter()
            .take_while(|row| row.kind != Kind::Context)
            .filter_map(|row| line_id(hunk, row))
            .collect()
    })
}

/// The same for a row of a side-by-side diff.
fn pair_block(pairs: &[(Cell, Cell)], (hunk, pair): (usize, usize)) -> Option<Vec<Line>> {
    let starts = changed(&pairs[pair]) && (pair == 0 || !changed(&pairs[pair - 1]));
    starts.then(|| {
        pairs[pair..]
            .iter()
            .take_while(|pair| changed(pair))
            .flat_map(|(left, right)| [left, right])
            .flatten()
            .filter_map(|row| line_id(hunk, row))
            .collect()
    })
}

/// A line of a row, when the row changes something.
fn line_id(hunk: usize, row: &Row) -> Option<Line> {
    match row.kind {
        Kind::Added => row.new.map(|number| (hunk, true, number)),
        Kind::Removed => row.old.map(|number| (hunk, false, number)),
        Kind::Context => None,
    }
}

/// Whether a row of a side-by-side diff has a changed line on either side.
fn changed((left, right): &(Cell, Cell)) -> bool {
    [left, right]
        .into_iter()
        .flatten()
        .any(|row| row.kind != Kind::Context)
}

/// The changed lines on an entry, the ones that can be picked.
fn entry_lines(built: &Built, index: usize) -> Vec<Line> {
    match &built.entries[index] {
        Entry::Line(hunk, row) => line_id(*hunk, &built.shown[*hunk].rows[*row])
            .into_iter()
            .collect(),
        Entry::Pair(hunk, pair) => {
            let (left, right) = &built.pairs[*hunk][*pair];
            [left, right]
                .into_iter()
                .flatten()
                .filter_map(|row| line_id(*hunk, row))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Pick the lines of an entry, or everything between it and the last pick when `range`.
fn select(state: &mut State, built: &Built, index: usize, range: bool) {
    let lines = entry_lines(built, index);
    if lines.is_empty() {
        return;
    }
    match state.anchor.filter(|_| range) {
        Some(anchor) => {
            let (from, to) = (anchor.min(index), anchor.max(index));
            for entry in from..=to {
                state.selected.extend(entry_lines(built, entry));
            }
        }
        None if lines.iter().all(|line| state.selected.contains(line)) => {
            for line in &lines {
                state.selected.remove(line);
            }
        }
        None => state.selected.extend(lines),
    }
    state.anchor = Some(index);
}

/// A click on a row that can be picked: `Some(true)` when it held Shift.
fn pick_row(ui: &Ui, rect: Rect, paint: &Paint<'_>, lines: &[Line]) -> Option<bool> {
    if paint.moves.is_none() || lines.is_empty() {
        return None;
    }
    let id = ui.make_persistent_id(("diff-pick", lines[0]));
    let response = ui.interact(rect, id, Sense::click());
    response
        .clicked()
        .then(|| ui.input(|input| input.modifiers.shift))
}

/// The arrow next to a change that moves it into the working directory.
fn gutter_arrow(
    ui: &Ui,
    center: egui::Pos2,
    paint: &Paint<'_>,
    lines: Vec<Line>,
    events: &mut Vec<Event>,
) {
    let Some(kind) = paint.moves else { return };
    let rect = Rect::from_center_size(center, vec2(22.0, 16.0));
    let id = ui.make_persistent_id(("diff-arrow", lines[0]));
    let response = ui.interact(rect, id, Sense::click());
    let label = match kind {
        Move::ToWork { .. } => t!("diff.move_change"),
        Move::Apply => t!("diff.apply_change"),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.to_string()));
    ui.painter().rect_filled(rect, 4, pal().accent);
    if response.hovered() {
        ui.painter().rect_stroke(
            rect,
            4,
            Stroke::new(1.5_f32, pal().ink),
            egui::StrokeKind::Outside,
        );
    }
    focus_ring(ui, &response, radius::CHECKBOX);
    let stroke = Stroke::new(1.5_f32, pal().on_accent);
    match (kind, paint.state_look.layout) {
        (Move::ToWork { work_left }, Layout::Split) => {
            double_chevron(ui.painter(), center, !work_left, stroke);
        }
        (Move::ToWork { .. }, Layout::Inline) => pull_arrow(ui.painter(), center, stroke),
        (Move::Apply, _) => enter_arrow(ui.painter(), center, stroke),
    }
    if response.on_hover_text(label).clicked() {
        events.push(Event::MoveLines(lines));
    }
}

fn file_row(ui: &Ui, rect: Rect, diff: &Diff, file: usize) {
    ui.painter().rect_filled(rect, 0.0, pal().card);
    ui.painter().text(
        pos2(rect.left() + 14.0, rect.center().y),
        Align2::LEFT_CENTER,
        &diff.files[file].path,
        FontId::monospace(text::SMALL),
        pal().ink,
    );
}

/// The fold arrow at the left of a hunk header: `true` when clicked.
fn fold_arrow(ui: &Ui, rect: Rect, paint: &Paint<'_>, hunk: usize, folded: bool) -> bool {
    let arrow = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(22.0, ROW));
    let response = ui.interact(
        arrow,
        ui.make_persistent_id(("diff-fold", paint.diff_serial, hunk)),
        Sense::click(),
    );
    let center = arrow.center();
    let (first, tip, last) = if folded {
        (vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0))
    } else {
        (vec2(-4.0, -2.0), vec2(0.0, 2.0), vec2(4.0, -2.0))
    };
    let tone = if response.hovered() {
        pal().ink
    } else {
        pal().muted
    };
    ui.painter().add(egui::Shape::line(
        vec![center + first, center + tip, center + last],
        Stroke::new(1.3_f32, tone),
    ));
    response.clicked()
}

/// A hunk's header: fold arrow, the `@@` range and its function, and the hunk's actions.
/// Gives `Some` when the arrow, or "Show" on a whitespace-only hunk, was clicked.
fn hunk_header(
    ui: &mut Ui,
    rect: Rect,
    paint: &Paint<'_>,
    hunk: usize,
    folded: bool,
    whitespace_only: bool,
    events: &mut Vec<Event>,
) -> Option<usize> {
    let shown = &paint.shown[hunk];
    let mut result = None;
    ui.painter().rect_filled(rect, 0.0, pal().rail);
    if fold_arrow(ui, rect, paint, hunk, folded) {
        result = Some(hunk);
    }
    let mut cursor = rect.left() + 38.0;
    let mono = FontId::monospace(text::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(shown.header_range(), mono, pal().muted);
    let width = galley.size().x;
    ui.painter().galley(
        pos2(cursor, rect.center().y - galley.size().y / 2.0),
        galley,
        pal().muted,
    );
    cursor += width + 10.0;
    let note = if whitespace_only {
        t!("diff.whitespace_only").into_owned()
    } else {
        shown.section.clone()
    };
    ui.painter().text(
        pos2(cursor, rect.center().y),
        Align2::LEFT_CENTER,
        note,
        FontId::proportional(text::SMALL),
        if whitespace_only {
            pal().muted
        } else {
            pal().ink.gamma_multiply(0.75)
        },
    );
    let mut right = rect.right() - 14.0;
    if whitespace_only {
        let label = t!("diff.show");
        let show = ActionButton::quiet(label).row();
        let place = rect
            .with_min_x(right - show.width(ui).ceil())
            .with_max_x(right);
        let id = ui.make_persistent_id(("diff-show", paint.diff_serial, hunk));
        if show.show_at(ui, id, place).clicked() {
            result = Some(hunk);
        }
        return result;
    }
    // The header is a line of the diff, so its buttons are as low as the lines are.
    let mut button = |ui: &mut Ui, label: String, icon: MenuIcon, key: &str| {
        let button = ActionButton::secondary(label).row().icon(icon);
        let place = rect
            .with_min_x(right - button.width(ui).ceil())
            .with_max_x(right);
        right = place.left() - control::GAP;
        let id = ui.make_persistent_id(("diff-hunk", key, paint.diff_serial, hunk));
        button.show_at(ui, id, place).clicked()
    };
    if let Some(kind) = paint.moves
        && button(ui, kind.hunk_label(), kind.icon(), "move")
    {
        events.push(Event::MoveHunk(hunk));
    }
    if paint.caps.revert_hunk
        && button(
            ui,
            t!("diff.revert_hunk").into_owned(),
            MenuIcon::Undo,
            "revert",
        )
    {
        events.push(Event::RevertHunk(hunk));
    }
    if paint.caps.stage_hunk
        && button(
            ui,
            t!("diff.stage_hunk").into_owned(),
            MenuIcon::Plus,
            "stage",
        )
    {
        events.push(Event::StageHunk(hunk));
    }
    if paint.caps.unstage_hunk
        && button(
            ui,
            t!("diff.unstage_hunk").into_owned(),
            MenuIcon::Minus,
            "unstage",
        )
    {
        events.push(Event::UnstageHunk(hunk));
    }
    result
}

fn fill(kind: Kind, colors: &Colors) -> Option<Color32> {
    match kind {
        Kind::Added => Some(colors.added),
        Kind::Removed => Some(colors.removed),
        Kind::Context => None,
    }
}

fn number(ui: &Ui, right: f32, y: f32, value: Option<usize>) {
    if let Some(value) = value {
        ui.painter().text(
            pos2(right, y),
            Align2::RIGHT_CENTER,
            value,
            FontId::monospace(text::SMALL),
            pal().muted,
        );
    }
}

fn sign(ui: &Ui, x: f32, y: f32, kind: Kind) {
    let (mark, color) = match kind {
        Kind::Added => ("+", pal().green),
        Kind::Removed => ("\u{2212}", pal().error),
        Kind::Context => return,
    };
    ui.painter().text(
        pos2(x, y),
        Align2::CENTER_CENTER,
        mark,
        FontId::monospace(text::CODE),
        color,
    );
}

fn inline_row(
    ui: &Ui,
    rect: Rect,
    paint: &Paint<'_>,
    at: (usize, usize),
    block: Option<Vec<Line>>,
    events: &mut Vec<Event>,
) {
    let row = &paint.shown[at.0].rows[at.1];
    if let Some(color) = fill(row.kind, &paint.colors) {
        ui.painter().rect_filled(rect, 0.0, color);
    }
    let y = rect.center().y;
    number(ui, rect.left() + 34.0, y, row.old);
    number(ui, rect.left() + 66.0, y, row.new);
    sign(ui, rect.left() + 90.0, y, row.kind);
    let clip = Rect::from_min_max(
        pos2(rect.left() + INLINE_TEXT - 4.0, rect.top()),
        rect.right_bottom(),
    );
    text(
        ui,
        clip,
        pos2(rect.left() + INLINE_TEXT, rect.top()),
        paint,
        row,
    );
    mark_selected(ui, rect, paint, line_id(at.0, row));
    if let Some(lines) = block {
        gutter_arrow(ui, pos2(rect.left() + 90.0, y), paint, lines, events);
    }
}

/// Tint a row whose line is picked, over what is drawn.
fn mark_selected(ui: &Ui, rect: Rect, paint: &Paint<'_>, line: Option<Line>) {
    let selected = |line| paint.selected.is_some_and(|lines| lines.contains(line));
    if !line.as_ref().is_some_and(selected) {
        return;
    }
    let accent = pal().accent;
    ui.painter().rect_filled(
        rect,
        0.0,
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 56),
    );
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        0.0,
        Stroke::new(1.0_f32, accent),
        egui::StrokeKind::Inside,
    );
}

/// The fill of one side of a compared row: changed lines that have a partner are `changed`,
/// and the gap opposite an added or removed line is tinted for what the other side has.
fn comparison_fill(cell: Option<&Row>, other: Option<&Row>, colors: &Colors) -> Option<Color32> {
    let changed = |row: &Row| row.kind != Kind::Context;
    match (cell, other) {
        (Some(row), Some(partner)) if changed(row) && changed(partner) => Some(colors.changed),
        (Some(row), _) => fill(row.kind, colors),
        (None, Some(partner)) if partner.kind == Kind::Added => Some(colors.added),
        (None, _) => Some(colors.filler),
    }
}

/// One row of a side-by-side diff: the old text, the numbers around the arrow, the new text.
fn pair_row(
    ui: &Ui,
    rect: Rect,
    paint: &Paint<'_>,
    at: (usize, usize),
    block: Option<Vec<Line>>,
    events: &mut Vec<Event>,
) {
    if !paint.gutter {
        plain_pair_row(ui, rect, paint, at);
        return;
    }
    let (left, right) = &paint.pairs[at.0][at.1];
    let mid = rect.center().x;
    let y = rect.center().y;
    let sides = [
        (
            Rect::from_min_max(rect.min, pos2(mid, rect.bottom())),
            left,
            true,
        ),
        (
            Rect::from_min_max(pos2(mid, rect.top()), rect.max),
            right,
            false,
        ),
    ];
    for (cell_rect, cell, old) in sides {
        let other = if old { right } else { left };
        if let Some(color) = comparison_fill(cell.as_ref(), other.as_ref(), &paint.colors) {
            ui.painter().rect_filled(cell_rect, 0.0, color);
        }
        let Some(row) = cell else { continue };
        let (number_at, clip, start) = if old {
            (
                mid + LEFT_NUMBER,
                Rect::from_min_max(rect.min, pos2(mid + LEFT_TEXT_END, rect.bottom())),
                rect.left() + 14.0,
            )
        } else {
            (
                mid + RIGHT_NUMBER,
                Rect::from_min_max(pos2(mid + RIGHT_TEXT - 4.0, rect.top()), rect.max),
                mid + RIGHT_TEXT,
            )
        };
        number(ui, number_at, y, if old { row.old } else { row.new });
        text(ui, clip, pos2(start, rect.top()), paint, row);
        mark_selected(ui, cell_rect, paint, line_id(at.0, row));
    }
    if let Some(lines) = block {
        gutter_arrow(ui, pos2(mid, y), paint, lines, events);
    }
}

/// The text of a row, with changed words marked and, if asked, blanks made visible.
fn text(ui: &Ui, clip: Rect, at: egui::Pos2, paint: &Paint<'_>, row: &Row) {
    let font = FontId::monospace(text::CODE);
    let mut job = LayoutJob::default();
    let word = match row.kind {
        Kind::Removed => paint.colors.word_removed,
        _ => paint.colors.word_added,
    };
    let mut piece = String::new();
    let mut now = (false, pal().ink);
    let flush = |job: &mut LayoutJob, piece: &mut String, (marked, ink): (bool, Color32)| {
        if piece.is_empty() {
            return;
        }
        let mut format = TextFormat::simple(font.clone(), ink);
        if marked {
            format.background = word;
        }
        job.append(piece, 0.0, format);
        piece.clear();
    };
    let mut colors = row.colors.iter().peekable();
    for (index, c) in row.text.char_indices() {
        while colors.next_if(|(end, _)| *end <= index).is_some() {}
        let ink = colors.peek().map_or(pal().ink, |(_, color)| *color);
        let next = (row.words.iter().any(|range| range.contains(&index)), ink);
        if next != now {
            flush(&mut job, &mut piece, now);
            now = next;
        }
        match c {
            '\t' if paint.show_chars => piece.push_str("\u{2192}   "),
            '\t' => piece.push_str("    "),
            ' ' if paint.show_chars => piece.push('\u{b7}'),
            _ => piece.push(c),
        }
    }
    flush(&mut job, &mut piece, now);
    let galley = ui.painter().layout_job(job);
    ui.painter().with_clip_rect(clip).galley(
        pos2(at.x - paint.h_offset, at.y + (ROW - galley.size().y) / 2.0),
        galley,
        pal().ink,
    );
    let _ = (paint.char_width, paint.state_look);
}

/// Tint the rows of the current change and give them an accent stripe, under what is drawn.
fn mark_current(ui: &Ui, rect: Rect, paint: &Paint<'_>, entry: &Entry) {
    let (hunk, header) = match entry {
        Entry::Hunk(hunk) | Entry::Whitespace(hunk) => (*hunk, true),
        Entry::Line(hunk, _) | Entry::Pair(hunk, _) => (*hunk, false),
        _ => return,
    };
    if paint.current != Some(hunk) {
        return;
    }
    let accent = pal().accent;
    let alpha = if header { 46 } else { 20 };
    ui.painter().rect_filled(
        rect,
        0.0,
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), alpha),
    );
    ui.painter()
        .rect_filled(Rect::from_min_size(rect.min, vec2(3.0, ROW)), 0.0, accent);
}

/// A row of a side-by-side diff with a number and a sign in each half.
fn plain_pair_row(ui: &Ui, rect: Rect, paint: &Paint<'_>, at: (usize, usize)) {
    let (left, right) = &paint.pairs[at.0][at.1];
    let half = rect.width() / 2.0;
    let sides = [
        (Rect::from_min_size(rect.min, vec2(half, ROW)), left, true),
        (
            Rect::from_min_size(pos2(rect.left() + half, rect.top()), vec2(half, ROW)),
            right,
            false,
        ),
    ];
    for (cell_rect, cell, old) in sides {
        let color = match cell {
            Some(row) => fill(row.kind, &paint.colors),
            None => Some(paint.colors.filler),
        };
        if let Some(color) = color {
            ui.painter().rect_filled(cell_rect, 0.0, color);
        }
        let Some(row) = cell else { continue };
        let y = cell_rect.center().y;
        number(
            ui,
            cell_rect.left() + 34.0,
            y,
            if old { row.old } else { row.new },
        );
        sign(ui, cell_rect.left() + 48.0, y, row.kind);
        let clip = Rect::from_min_max(
            pos2(cell_rect.left() + 60.0, cell_rect.top()),
            cell_rect.right_bottom(),
        );
        text(
            ui,
            clip,
            pos2(cell_rect.left() + 64.0, cell_rect.top()),
            paint,
            row,
        );
    }
    ui.painter().line_segment(
        [
            pos2(rect.left() + half, rect.top()),
            pos2(rect.left() + half, rect.bottom()),
        ],
        Stroke::new(1.0_f32, pal().line),
    );
}
