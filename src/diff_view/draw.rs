//! The rows of a diff: hunk headers, numbered lines inline, and the two halves side by side.

use super::model::{Cell, Kind, Row, Shown};
use super::{Caps, Colors, Entry, Event, Icon, Layout, ROW, State, pill, pill_width};
use crate::git::Diff;
use crate::{Color32, FontId, Stroke, Ui, pal};
use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Rect, Sense, pos2, vec2};

/// Width of the line numbers and the sign before the text, inline.
const INLINE_TEXT: f32 = 104.0;
/// The same for one half of a side-by-side diff.
const SPLIT_TEXT: f32 = 64.0;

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
    let font = FontId::monospace(13.0);
    let char_width = ui
        .painter()
        .layout_no_wrap("0".into(), font, pal().ink)
        .size()
        .x;
    if built.entries.is_empty() {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(t!("git.diff.empty")).color(pal().muted));
        });
        state.built = Some(built);
        return;
    }
    let area = ui.available_rect_before_wrap();
    let split = state.look.layout == Layout::Split;
    let text_width = if split {
        area.width() / 2.0 - SPLIT_TEXT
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
        colors: Colors::changes(),
        show_chars: state.look.show_chars,
        char_width,
        h_offset: state.h_offset,
        caps,
        state_look: state.look,
        diff_serial: diff.serial,
        shown: &built.shown,
        current: built.changes.get(state.current).copied(),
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
                        inline_row(ui, rect, &paint, &built.shown[*hunk].rows[*row]);
                    }
                    Entry::Pair(hunk, pair) => {
                        let (left, right) = &built.pairs[*hunk][*pair];
                        pair_row(ui, rect, &paint, left, right);
                    }
                    Entry::File(file) => file_row(ui, rect, diff, *file),
                    Entry::Binary => {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            t!("diff.binary"),
                            FontId::proportional(13.0),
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
}

fn file_row(ui: &Ui, rect: Rect, diff: &Diff, file: usize) {
    ui.painter().rect_filled(rect, 0.0, pal().card);
    ui.painter().text(
        pos2(rect.left() + 14.0, rect.center().y),
        Align2::LEFT_CENTER,
        &diff.files[file].path,
        FontId::monospace(12.5),
        pal().ink,
    );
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
    if response.clicked() {
        result = Some(hunk);
    }
    let mut cursor = rect.left() + 38.0;
    let mono = FontId::monospace(12.0);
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
        FontId::proportional(12.0),
        if whitespace_only {
            pal().muted
        } else {
            pal().ink.gamma_multiply(0.75)
        },
    );
    let mut right = rect.right() - 14.0;
    if whitespace_only {
        let label = t!("diff.show");
        let response = ui.interact(
            Rect::from_min_max(pos2(right - 50.0, rect.top()), pos2(right, rect.bottom())),
            ui.make_persistent_id(("diff-show", paint.diff_serial, hunk)),
            Sense::click(),
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.to_string()));
        ui.painter().text(
            pos2(right, rect.center().y),
            Align2::RIGHT_CENTER,
            label,
            FontId::proportional(12.5),
            pal().accent,
        );
        if response.clicked() {
            result = Some(hunk);
        }
        return result;
    }
    let mut button = |ui: &mut Ui, label: String, icon: Icon, key: &str| {
        let width = pill_width(ui, &label);
        let at = Rect::from_min_size(
            pos2(right - width, rect.center().y - 10.0),
            vec2(width, 20.0),
        );
        right -= width + 8.0;
        pill(
            ui,
            ui.make_persistent_id(("diff-hunk", key, paint.diff_serial, hunk)),
            at,
            &label,
            icon,
        )
    };
    if paint.caps.revert_hunk
        && button(
            ui,
            t!("diff.revert_hunk").into_owned(),
            Icon::Undo,
            "revert",
        )
    {
        events.push(Event::RevertHunk(hunk));
    }
    if paint.caps.stage_hunk && button(ui, t!("diff.stage_hunk").into_owned(), Icon::Plus, "stage")
    {
        events.push(Event::StageHunk(hunk));
    }
    if paint.caps.unstage_hunk
        && button(
            ui,
            t!("diff.unstage_hunk").into_owned(),
            Icon::Minus,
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
            FontId::monospace(12.0),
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
        FontId::monospace(13.0),
        color,
    );
}

fn inline_row(ui: &Ui, rect: Rect, paint: &Paint<'_>, row: &Row) {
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
}

fn pair_row(ui: &Ui, rect: Rect, paint: &Paint<'_>, left: &Cell, right: &Cell) {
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
            pos2(cell_rect.left() + SPLIT_TEXT - 4.0, cell_rect.top()),
            cell_rect.right_bottom(),
        );
        text(
            ui,
            clip,
            pos2(cell_rect.left() + SPLIT_TEXT, cell_rect.top()),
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

/// The text of a row, with changed words marked and, if asked, blanks made visible.
fn text(ui: &Ui, clip: Rect, at: egui::Pos2, paint: &Paint<'_>, row: &Row) {
    let font = FontId::monospace(13.0);
    let mut job = LayoutJob::default();
    let word = match row.kind {
        Kind::Removed => paint.colors.word_removed,
        _ => paint.colors.word_added,
    };
    let mut start = 0;
    let mut piece = String::new();
    let mut marked = false;
    let flush = |job: &mut LayoutJob, piece: &mut String, marked: bool| {
        if piece.is_empty() {
            return;
        }
        let mut format = TextFormat::simple(font.clone(), pal().ink);
        if marked {
            format.background = word;
        }
        job.append(piece, 0.0, format);
        piece.clear();
    };
    for (index, c) in row.text.char_indices() {
        let now = row.words.iter().any(|range| range.contains(&index));
        if now != marked {
            flush(&mut job, &mut piece, marked);
            marked = now;
        }
        let _ = start;
        start = index;
        match c {
            '\t' if paint.show_chars => piece.push_str("\u{2192}   "),
            '\t' => piece.push_str("    "),
            ' ' if paint.show_chars => piece.push('\u{b7}'),
            _ => piece.push(c),
        }
    }
    flush(&mut job, &mut piece, marked);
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
