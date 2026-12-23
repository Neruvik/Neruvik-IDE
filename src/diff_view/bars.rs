//! The two rows above a diff: the file and what can be done with it, and the view options.

use super::{
    Caps, Event, Icon, Layout, Move, State, Whitespace, crumbs, double_chevron, mode_label, pill,
    pill_width,
};
use crate::git::Diff;
use crate::{Color32, FontId, Stroke, Ui, chrome, pal};
use egui::{Align2, Rect, Sense, pos2, vec2};

const BAR: f32 = 44.0;

/// The file name with its counts on the left, the file's actions on the right.
pub(super) fn title(
    ui: &mut Ui,
    diff: &Diff,
    caps: Caps,
    selected: usize,
    events: &mut Vec<Event>,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR), Sense::hover());
    let painter = ui.painter();
    let mut x = rect.left() + 14.0;
    let mono = FontId::monospace(13.0);
    let text = |x: &mut f32, value: &str, color: Color32, font: &FontId| {
        let galley = painter.layout_no_wrap(value.to_owned(), font.clone(), color);
        painter.galley(
            pos2(*x, rect.center().y - galley.size().y / 2.0),
            std::sync::Arc::clone(&galley),
            color,
        );
        *x += galley.size().x;
    };
    if let Some((from, to)) = &diff.sides {
        chip(ui, &mut x, rect.center().y, from, to);
    }
    match &diff.path {
        Some(path) => {
            let (dir, name) = crumbs(path);
            text(&mut x, &dir, pal().muted, &mono);
            text(&mut x, &name, pal().ink, &FontId::monospace(13.5));
        }
        None => text(&mut x, &diff.title, pal().ink, &FontId::proportional(13.5)),
    }
    x += 10.0;
    text(&mut x, &format!("+{}", diff.added), pal().green, &mono);
    x += 8.0;
    text(
        &mut x,
        &format!("\u{2212}{}", diff.removed),
        pal().error,
        &mono,
    );

    let mut right = rect.right() - 14.0;
    let mut place = |ui: &mut Ui, label: String, icon: Icon, key: &str| {
        let width = pill_width(ui, &label) + 6.0;
        let button = Rect::from_min_size(
            pos2(right - width, rect.center().y - 14.0),
            vec2(width, 28.0),
        );
        right -= width + 8.0;
        pill(
            ui,
            ui.make_persistent_id(("diff-title", key)),
            button,
            &label,
            icon,
        )
    };
    if diff.path.is_some()
        && place(
            ui,
            t!("git.diff.open_file").into_owned(),
            Icon::Open,
            "open",
        )
    {
        events.push(Event::OpenFile);
    }
    if let Some(kind) = caps.move_changes {
        move_buttons(ui, kind, caps.can_undo, selected, &mut place, events);
    }
    if caps.revert_file
        && place(
            ui,
            t!("diff.revert_changes").into_owned(),
            Icon::Undo,
            "revert",
        )
    {
        events.push(Event::RevertFile);
    }
    match caps.stage_file {
        Some(false) if place(ui, t!("diff.stage_file").into_owned(), Icon::Plus, "stage") => {
            events.push(Event::StageFile);
        }
        Some(true)
            if place(
                ui,
                t!("diff.unstage_file").into_owned(),
                Icon::Minus,
                "unstage",
            ) =>
        {
            events.push(Event::UnstageFile);
        }
        _ => {}
    }
}

/// The two sides of a comparison in a pill: `base → other`. `x` moves past it.
fn chip(ui: &Ui, x: &mut f32, y: f32, from: &str, to: &str) {
    let font = FontId::proportional(12.0);
    let bold = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), pal().ink)
    };
    let (left, arrow, right) = if to.is_empty() {
        (
            bold(from),
            bold(""),
            bold(&t!("git.compare.note.read_only")),
        )
    } else {
        (bold(from), bold("\u{2192}"), bold(to))
    };
    let width = left.size().x + arrow.size().x + right.size().x + 30.0;
    let rect = Rect::from_min_size(pos2(*x, y - 11.0), vec2(width, 22.0));
    ui.painter().rect_filled(rect, 11, pal().hover);
    let mut at = rect.left() + 10.0;
    let last = if to.is_empty() {
        pal().muted
    } else {
        pal().ink
    };
    for (galley, color) in [(left, pal().ink), (arrow, pal().muted), (right, last)] {
        let size = galley.size();
        ui.painter()
            .galley(pos2(at, y - size.y / 2.0), galley, color);
        at += size.x + 5.0;
    }
    *x = rect.right() + 12.0;
}

/// Inline or side by side, whitespace, and the counters with their arrows.
pub(super) fn options(ui: &mut Ui, state: &mut State, caps: Caps, events: &mut Vec<Event>) {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR), Sense::hover());
    let mut x = bar.left() + 14.0;
    let top = bar.center().y - 15.0;
    let looked = state.look;
    if let Some(layout) = segmented(ui, &mut x, top, state.look.layout) {
        state.look.layout = layout;
    }
    x += 10.0;
    let mut right = bar.right() - 14.0;
    if let Some((at, total)) = caps.file {
        let label = format!("{} {} / {total}", t!("diff.file"), at + 1);
        let more = at + 1 < total;
        let less = at > 0;
        if let Some(step) = counter(ui, &mut right, top, &label, "file", [less, more], false) {
            events.push(Event::File(step));
        }
        right -= 14.0;
    }
    let total = state.change_count();
    if total > 0 {
        let label = format!(
            "{} {} / {total}",
            t!("diff.change"),
            state.current_change() + 1
        );
        let (before, after) = caps
            .file
            .map_or((false, false), |(at, files)| (at > 0, at + 1 < files));
        let enabled = [
            state.current_change() > 0 || before,
            state.current_change() + 1 < total || after,
        ];
        if let Some(step) = counter(ui, &mut right, top, &label, "change", enabled, true) {
            let edge = if step < 0 {
                state.current_change() == 0
            } else {
                state.current_change() + 1 >= total
            };
            if edge {
                events.push(Event::Neighbor(step));
            } else {
                state.step(step);
            }
        }
    }
    let whole_room = right - x - 12.0;
    let taken = if state.two_views() { COLLAPSE } else { 0.0 };
    let room = (whole_room - taken).max(60.0);
    whitespace(ui, state, pos2(x, top), room, events);
    let used = picker_width(ui, state.look.whitespace, room) + 10.0;
    let beside = pos2(x + used, top);
    if state.two_views() {
        let mut collapse = !state.look.whole;
        collapse_toggle(ui, beside, whole_room - used, &mut collapse);
        state.look.whole = !collapse;
    } else if state.look.layout == Layout::Split
        && let Some(kind) = caps.move_changes
    {
        arrow_hint(ui, beside, room - used, kind);
    }
    if state.look != looked {
        events.push(Event::Look { keep: None });
    }
}

/// The Inline | Side by side switch.
fn segmented(ui: &mut Ui, x: &mut f32, top: f32, current: Layout) -> Option<Layout> {
    let labels = [
        (Layout::Inline, t!("diff.inline")),
        (Layout::Split, t!("diff.side_by_side")),
    ];
    let font = FontId::proportional(12.5);
    let widths: Vec<f32> = labels
        .iter()
        .map(|(_, label)| {
            ui.painter()
                .layout_no_wrap(label.to_string(), font.clone(), pal().ink)
                .size()
                .x
                + 26.0
        })
        .collect();
    let whole = Rect::from_min_size(pos2(*x, top), vec2(widths.iter().sum::<f32>() + 4.0, 30.0));
    ui.painter().rect(
        whole,
        8,
        pal().card,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
    let mut chosen = None;
    let mut at = whole.left() + 2.0;
    for ((layout, label), width) in labels.iter().zip(&widths) {
        let rect = Rect::from_min_size(pos2(at, whole.top() + 2.0), vec2(*width, 26.0));
        let selected = current == *layout;
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("diff-layout", label.to_string())),
            Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, selected, label.to_string())
        });
        if selected {
            ui.painter().rect_filled(rect, 6, pal().active);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, 6, pal().hover);
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            font.clone(),
            if selected {
                pal().active_ink
            } else {
                pal().muted
            },
        );
        if response.clicked() {
            chosen = Some(*layout);
        }
        at += width;
    }
    *x = whole.right();
    chosen
}

fn whitespace(ui: &mut Ui, state: &mut State, at: egui::Pos2, room: f32, events: &mut Vec<Event>) {
    let mut keep = state.keep;
    let keep_change = whitespace_picker(
        ui,
        at,
        room,
        &mut state.look.whitespace,
        Some(&mut state.look.show_chars),
        Some(&mut keep),
    );
    if let Some(keep) = keep_change {
        state.keep = keep;
        events.push(Event::Look { keep: Some(keep) });
    }
}

/// One two-line row of a menu with a check mark on the chosen one. `true` when clicked.
pub(crate) fn menu_row(ui: &mut Ui, title: &str, hint: &str, selected: bool) -> bool {
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    if response.hovered() || selected {
        let fill = if selected { pal().active } else { pal().hover };
        ui.painter().rect_filled(row, 6, fill);
    }
    let ink = if selected {
        pal().active_ink
    } else {
        pal().ink
    };
    if selected {
        ui.painter().text(
            pos2(row.left() + 14.0, row.center().y),
            Align2::CENTER_CENTER,
            "\u{2713}",
            FontId::proportional(13.0),
            ink,
        );
    }
    ui.painter().text(
        pos2(row.left() + 30.0, row.top() + 12.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.0),
        ink,
    );
    ui.painter().text(
        pos2(row.left() + 30.0, row.top() + 27.0),
        Align2::LEFT_CENTER,
        hint,
        FontId::proportional(11.0),
        pal().muted,
    );
    response.clicked()
}

fn whitespace_label(mode: Whitespace) -> String {
    format!("{} {}", t!("diff.ws.label"), mode_label(mode))
}

/// How wide the whitespace button is when it has this much room.
fn picker_width(ui: &Ui, mode: Whitespace, room: f32) -> f32 {
    let font = FontId::proportional(12.5);
    let label = ui
        .painter()
        .layout_no_wrap(whitespace_label(mode), font, pal().ink);
    (label.size().x + 52.0).max(150.0).min(room)
}

/// How much room the switch of [`collapse_toggle`] needs with a gap before it.
pub(crate) const COLLAPSE: f32 = 40.0;

/// The switch that folds long runs of unchanged lines, with only an icon when there is no room
/// for its label; how wide it is.
pub(crate) fn collapse_toggle(ui: &mut Ui, at: egui::Pos2, room: f32, on: &mut bool) -> f32 {
    let label = t!("diff.collapse");
    let font = FontId::proportional(12.5);
    let ink = if *on { pal().active_ink } else { pal().muted };
    let text = ui.painter().layout_no_wrap(label.to_string(), font, ink);
    let labelled = text.size().x + 24.0 <= room;
    let width = if labelled { text.size().x + 24.0 } else { 30.0 };
    let rect = Rect::from_min_size(at, vec2(width, 30.0));
    let response = ui.interact(rect, ui.make_persistent_id("diff-collapse"), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, *on, label.to_string())
    });
    let fill = match (*on, response.hovered()) {
        (true, _) => pal().active,
        (false, true) => pal().hover,
        (false, false) => pal().card,
    };
    let border = Stroke::new(1.0_f32, pal().line);
    ui.painter()
        .rect(rect, 8, fill, border, egui::StrokeKind::Inside);
    if labelled {
        ui.painter()
            .galley(rect.center() - text.size() / 2.0, text, ink);
    } else {
        // Two arrows that meet.
        for down in [-1.0, 1.0] {
            let tip = rect.center() + vec2(0.0, 2.0 * down);
            let wings = [-4.0, 4.0].map(|x| tip + vec2(x, 4.0 * down));
            let arrow = vec![wings[0], tip, wings[1]];
            ui.painter()
                .add(egui::Shape::line(arrow, Stroke::new(1.5_f32, ink)));
        }
    }
    let hint = if labelled {
        t!("diff.collapse_hint").into_owned()
    } else {
        format!("{label}: {}", t!("diff.collapse_hint"))
    };
    if response.on_hover_text(hint).clicked() {
        *on = !*on;
    }
    width
}

/// The whitespace button and its menu. Gives the new "remember for this project" choice when it
/// was toggled. `chars` and `keep` are left out where the menu does not offer them.
pub(crate) fn whitespace_picker(
    ui: &mut Ui,
    at: egui::Pos2,
    room: f32,
    mode: &mut Whitespace,
    chars: Option<&mut bool>,
    keep: Option<&mut bool>,
) -> Option<bool> {
    let label = whitespace_label(*mode);
    let rect = Rect::from_min_size(at, vec2(picker_width(ui, *mode, room), 30.0));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let mut keep_change = None;
    chrome::picker(
        &mut ui,
        "diff-whitespace",
        rect.width(),
        &format!("\u{b6}  {label}"),
        None,
        |ui| {
            ui.set_min_width(250.0);
            for option in Whitespace::ALL {
                let (title, hint) = mode_texts(option);
                if menu_row(ui, &title, &hint, *mode == option) {
                    *mode = option;
                }
            }
            ui.separator();
            if let Some(chars) = chars {
                ui.checkbox(chars, t!("diff.ws.chars"));
            }
            if let Some(keep) = keep {
                let mut value = *keep;
                if ui.checkbox(&mut value, t!("diff.ws.remember")).changed() {
                    keep_change = Some(value);
                }
            }
        },
    );
    keep_change
}

fn mode_texts(mode: Whitespace) -> (String, String) {
    let (title, hint) = match mode {
        Whitespace::Keep => (t!("diff.ws.keep"), t!("diff.ws.keep_hint")),
        Whitespace::EndOfLine => (t!("diff.ws.eol"), "git diff --ignore-space-at-eol".into()),
        Whitespace::Amount => (t!("diff.ws.amount"), "git diff -b".into()),
        Whitespace::All => (t!("diff.ws.all"), "git diff -w".into()),
        Whitespace::BlankLines => (t!("diff.ws.blank"), "git diff --ignore-blank-lines".into()),
    };
    (title.into_owned(), hint.into_owned())
}

/// "Change 2 / 3" with its two arrows, placed from `right` leftwards. Gives the step taken.
pub(crate) fn counter(
    ui: &mut Ui,
    right: &mut f32,
    top: f32,
    label: &str,
    key: &str,
    enabled: [bool; 2],
    vertical: bool,
) -> Option<isize> {
    let mut step = None;
    let size = 30.0;
    for (index, direction) in [(1, 1_isize), (0, -1)] {
        let rect = Rect::from_min_size(pos2(*right - size, top), vec2(size, size));
        *right -= size + 6.0;
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("diff-step", key, index)),
            Sense::click(),
        );
        let name = if index == 1 {
            t!("diff.next", what = key)
        } else {
            t!("diff.previous", what = key)
        };
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.to_string()));
        let live = enabled[index];
        let fill = if response.hovered() && live {
            pal().hover
        } else {
            pal().card
        };
        ui.painter().rect(
            rect,
            8,
            fill,
            Stroke::new(1.0_f32, pal().line),
            egui::StrokeKind::Inside,
        );
        let color = if live {
            pal().ink
        } else {
            pal().muted.gamma_multiply(0.5)
        };
        let c = rect.center();
        let wing = 4.0;
        let points = match (vertical, direction > 0) {
            (true, false) => [
                c + vec2(-wing, 2.0),
                c + vec2(0.0, -2.0),
                c + vec2(wing, 2.0),
            ],
            (true, true) => [
                c + vec2(-wing, -2.0),
                c + vec2(0.0, 2.0),
                c + vec2(wing, -2.0),
            ],
            (false, false) => [
                c + vec2(2.0, -wing),
                c + vec2(-2.0, 0.0),
                c + vec2(2.0, wing),
            ],
            (false, true) => [
                c + vec2(-2.0, -wing),
                c + vec2(2.0, 0.0),
                c + vec2(-2.0, wing),
            ],
        };
        ui.painter().add(egui::Shape::line(
            points.to_vec(),
            Stroke::new(1.5_f32, color),
        ));
        if response.clicked() && live {
            step = Some(direction);
        }
    }
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), pal().muted);
    *right -= galley.size().x + 4.0;
    ui.painter().galley(
        pos2(*right, top + 15.0 - galley.size().y / 2.0),
        galley,
        pal().muted,
    );
    step
}

/// The names of the two versions above the halves of a side-by-side diff.
pub(super) fn side_labels(ui: &mut Ui, diff: &Diff) {
    let Some((left, right)) = &diff.labels else {
        return;
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().rail);
    let half = rect.width() / 2.0;
    for (index, (name, note)) in [left, right].into_iter().enumerate() {
        let x = rect.left() + half * index as f32 + 14.0;
        let galley = ui
            .painter()
            .layout_no_wrap(name.clone(), FontId::monospace(12.0), pal().ink);
        let width = galley.size().x;
        ui.painter().galley(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            pal().ink,
        );
        ui.painter().text(
            pos2(x + width + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            note,
            FontId::proportional(12.0),
            pal().muted,
        );
    }
}

/// "Move selected lines" and "Undo move": the pills for moving lines out of the diff. The first
/// is dimmed until a line is picked, and a stash offers it only then.
fn move_buttons(
    ui: &mut Ui,
    kind: Move,
    can_undo: bool,
    selected: usize,
    place: &mut impl FnMut(&mut Ui, String, Icon, &str) -> bool,
    events: &mut Vec<Event>,
) {
    let (label, icon) = match kind {
        Move::ToWork { .. } => (t!("diff.move_selected"), Icon::Pull),
        Move::Apply => (t!("diff.apply_selected"), Icon::Enter),
    };
    if matches!(kind, Move::ToWork { .. }) || selected > 0 {
        let clicked = ui
            .scope(|ui| {
                if selected == 0 {
                    ui.set_opacity(0.5);
                }
                place(ui, label.into_owned(), icon, "move-selected")
            })
            .inner;
        if clicked && selected > 0 {
            events.push(Event::MoveSelected);
        }
    }
    if can_undo
        && place(
            ui,
            t!("diff.undo_move").into_owned(),
            Icon::Undo,
            "undo-move",
        )
    {
        events.push(Event::MoveUndo);
    }
}

/// The note next to the whitespace button of a side-by-side diff that has move arrows.
fn arrow_hint(ui: &Ui, at: egui::Pos2, room: f32, kind: Move) {
    let text = match kind {
        Move::ToWork { .. } => t!("diff.hint_move"),
        Move::Apply => t!("diff.hint_apply"),
    };
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), FontId::proportional(12.0), pal().muted);
    let width = galley.size().x + 40.0;
    if width > room {
        return;
    }
    let rect = Rect::from_min_size(at, vec2(width, 30.0));
    ui.painter().rect(
        rect,
        8,
        pal().rail,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
    let stroke = Stroke::new(1.4_f32, pal().muted);
    match kind {
        Move::ToWork { work_left } => {
            double_chevron(
                ui.painter(),
                pos2(rect.left() + 16.0, rect.center().y),
                !work_left,
                stroke,
            );
        }
        Move::Apply => super::enter_arrow(
            ui.painter(),
            pos2(rect.left() + 16.0, rect.center().y),
            stroke,
        ),
    }
    ui.painter().galley(
        pos2(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0),
        galley,
        pal().muted,
    );
}
