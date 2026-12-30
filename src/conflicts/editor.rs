//! The 3-way merge editor: its bars around the texts of [`columns`](super::columns).

use super::columns::{self, Editor};
use super::{Click, Info, Labels, shorten};
use crate::badge::{Badge, Tone};
use crate::button::{ActionButton, focus_ring};
use crate::diff_view::bars::{counter, picker_width, whitespace_picker};
use crate::menu;
use crate::merge::{Column, Look, Side, Which};
use crate::theme::{control, radius};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Color32, FontId, Path, Stroke, Ui, pal};
use egui::{Align2, Rect, Sense, pos2, vec2};

const BAR: f32 = 44.0;
const OPTIONS: f32 = 42.0;
/// The row of the legend where it does not fit beside the options.
const LEGEND: f32 = 26.0;
const HEADERS: f32 = 44.0;
const FOOTER: f32 = 54.0;

/// The least height of the texts.
const LEAST: f32 = 20.0;

fn tint(color: Color32, opacity: f32) -> Color32 {
    color.gamma_multiply(opacity)
}

/// The fill of a change in the legend and in the columns.
pub(super) fn look_color(look: Look) -> Color32 {
    match look {
        Look::Changed => tint(pal().blue, 0.2),
        Look::Added => tint(pal().green, 0.24),
        Look::Deleted => tint(pal().muted, 0.2),
        Look::Conflict => tint(pal().error, 0.26),
    }
}

/// The whole editor: file bar, options, column titles, rows and the footer.
pub(super) fn draw(
    app: &mut App,
    ui: &mut Ui,
    editor: &mut Editor,
    path: &Path,
    labels: &Labels,
    info: &Info,
    clicks: &mut Vec<Click>,
) {
    file_bar(ui, editor, path, info, clicks);
    options_bar(ui, editor, clicks);
    separator(ui);
    headers(ui, editor, path, labels);
    separator(ui);
    let height = (ui.available_height() - FOOTER - 1.0).max(LEAST);
    app.merge_columns(ui, editor, height, clicks);
    separator(ui);
    footer(ui, editor, clicks);
}

fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().line);
}

fn text_at(ui: &Ui, x: f32, y: f32, value: &str, font: FontId, color: Color32) -> f32 {
    let galley = ui.painter().layout_no_wrap(value.to_owned(), font, color);
    let width = galley.size().x;
    ui.painter()
        .galley(pos2(x, y - galley.size().y / 2.0), galley, color);
    width
}

pub(super) fn conflict_badge(ui: &Ui, center: egui::Pos2) {
    let color = pal().error;
    let rect = Rect::from_center_size(center, vec2(19.0, 19.0));
    ui.painter().rect(
        rect,
        4,
        color.gamma_multiply(0.18),
        Stroke::new(1.0_f32, color.gamma_multiply(0.7)),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        "U",
        FontId::monospace(11.0),
        color,
    );
}

/// The file's name with its counts, and the counter of conflicts.
pub(super) fn bar_start(ui: &mut Ui, path: &Path) -> (Rect, f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR), Sense::hover());
    conflict_badge(ui, pos2(rect.left() + 24.0, rect.center().y));
    let (dir, name) = crate::diff_view::crumbs(path);
    let mut x = rect.left() + 42.0;
    x += text_at(
        ui,
        x,
        rect.center().y,
        &dir,
        FontId::monospace(12.0),
        pal().muted,
    );
    x += text_at(
        ui,
        x,
        rect.center().y,
        &name,
        FontId::monospace(13.5),
        pal().ink,
    );
    (rect, x + 10.0)
}

fn file_bar(ui: &mut Ui, editor: &mut Editor, path: &Path, info: &Info, clicks: &mut Vec<Click>) {
    let (rect, x) = bar_start(ui, path);
    let merge = &editor.merge;
    let stats = format!(
        "{} \u{b7} {}",
        crate::i18n::plural("conflicts.stats.conflicts", merge.conflict_count()),
        crate::i18n::plural("conflicts.stats.changes", merge.plain_change_count()),
    );
    let stats = Badge::new(stats, Tone::Neutral).lay_out(ui.painter());
    let after = stats.paint(ui.painter(), x, rect.center().y).right() + 8.0;
    if info.agent_available {
        let button = ActionButton::secondary(t!("conflicts.agent")).toolbar();
        let size = vec2(button.width(ui).ceil(), control::TOOLBAR);
        let place = Rect::from_min_size(pos2(after, rect.center().y - size.y / 2.0), size);
        let id = ui.make_persistent_id("conflicts-agent");
        let tip = t!("conflicts.agent.tooltip");
        let response = button.enabled(info.agent_idle).show_at(ui, id, place);
        let response = response
            .on_hover_text(tip.clone())
            .on_disabled_hover_text(tip);
        if response.clicked() {
            clicks.push(Click::Agent);
        }
    }
    let count = merge.conflict_count();
    if count > 0 {
        let mut right = rect.right() - 14.0;
        let label = format!(
            "{} {} / {}",
            t!("conflicts.counter"),
            (editor.current + 1).min(count),
            count
        );
        let enabled = [editor.current > 0, editor.current + 1 < count];
        if let Some(step) = counter(
            ui,
            &mut right,
            rect.top() + 7.0,
            &label,
            "conflict",
            enabled,
            true,
        ) {
            clicks.push(Click::Step(step));
        }
    }
}

fn options_bar(ui: &mut Ui, editor: &mut Editor, clicks: &mut Vec<Click>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), OPTIONS), Sense::hover());
    let top = rect.center().y - control::TOOLBAR / 2.0;
    let mut x = rect.left() + 14.0;
    // Apply non-conflicting changes.
    let button = ActionButton::secondary(t!("conflicts.apply_plain"))
        .toolbar()
        .icon(MenuIcon::Check);
    let size = vec2(button.width(ui).ceil(), control::TOOLBAR);
    let apply = Rect::from_min_size(pos2(x, top), size);
    let id = ui.make_persistent_id("conflicts-apply-plain");
    let response = button.show_at(ui, id, apply);
    egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_min_width(230.0);
            let entries = [
                (Which::All, t!("conflicts.apply_plain.all")),
                (Which::Local, t!("conflicts.apply_plain.left")),
                (Which::Incoming, t!("conflicts.apply_plain.right")),
            ];
            for (which, title) in entries {
                let count = editor.merge.open_plain_count(which);
                let text = format!("{title} ({count})");
                if menu::item_if(ui, count > 0, text).clicked() {
                    clicks.push(Click::ApplyPlain(which));
                }
            }
        });
    x = apply.right() + control::GAP;
    // Show base. The components have no button with a text that stays selected.
    let label = t!("conflicts.show_base");
    let width = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), pal().ink)
        .size()
        .x
        + 46.0;
    let base = Rect::from_min_size(pos2(x, top), vec2(width, control::TOOLBAR));
    let response = ui.interact(
        base,
        ui.make_persistent_id("conflicts-show-base"),
        Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            true,
            editor.show_base,
            label.to_string(),
        )
    });
    let fill = if editor.show_base {
        pal().active
    } else if response.hovered() {
        pal().hover
    } else {
        pal().card
    };
    ui.painter().rect(
        base,
        6,
        fill,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
    layers_icon(ui, pos2(base.left() + 16.0, base.center().y), pal().ink);
    ui.painter().text(
        pos2(base.left() + 30.0, base.center().y),
        Align2::LEFT_CENTER,
        &label,
        FontId::proportional(12.5),
        pal().ink,
    );
    focus_ring(ui, &response, radius::SMALL);
    if response.clicked() {
        clicks.push(Click::ToggleBase);
    }
    x = base.right() + 8.0;
    // Whitespace.
    let mut mode = editor.merge.mode();
    let room = 220.0;
    whitespace_picker(ui, pos2(x, rect.top() + 6.0), room, &mut mode, None, None);
    if mode != editor.merge.mode() {
        clicks.push(Click::Whitespace(mode));
    }
    let taken = x + picker_width(ui, mode, room) + control::GAP;
    if rect.right() - legend_width(ui) >= taken {
        legend(ui, rect);
    } else {
        let size = vec2(ui.available_width(), LEGEND);
        let (below, _) = ui.allocate_exact_size(size, Sense::hover());
        legend(ui, below);
    }
}

fn layers_icon(ui: &Ui, at: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    for (shift, extra) in [(-3.5_f32, 0.0_f32), (0.0, 0.0), (3.5, 0.0)] {
        let _ = extra;
        ui.painter().add(egui::Shape::line(
            vec![
                at + vec2(-6.0, shift),
                at + vec2(0.0, shift - 3.0),
                at + vec2(6.0, shift),
                at + vec2(0.0, shift + 3.0),
                at + vec2(-6.0, shift),
            ],
            stroke,
        ));
    }
}

/// What the legend explains, from the right edge.
const LEGEND_ENTRIES: [(Look, &str); 4] = [
    (Look::Conflict, "conflicts.legend.conflict"),
    (Look::Deleted, "conflicts.legend.deleted"),
    (Look::Added, "conflicts.legend.added"),
    (Look::Changed, "conflicts.legend.changed"),
];
/// Between the right edge and the legend, from the swatch to its label, and between two entries.
const LEGEND_EDGE: f32 = 16.0;
const LEGEND_SWATCH: f32 = 20.0;
const LEGEND_GAP: f32 = 12.0;

fn legend_label(ui: &Ui, key: &str) -> std::sync::Arc<egui::Galley> {
    let font = FontId::proportional(crate::theme::text::SMALL);
    ui.painter()
        .layout_no_wrap(t!(key).into_owned(), font, pal().muted)
}

/// The room the legend takes from the right edge.
fn legend_width(ui: &Ui) -> f32 {
    let entries = LEGEND_ENTRIES
        .iter()
        .map(|(_, key)| legend_label(ui, key).size().x + LEGEND_SWATCH + LEGEND_GAP)
        .sum::<f32>();
    LEGEND_EDGE + entries
}

/// The colours of the legend, from the right edge.
fn legend(ui: &Ui, rect: Rect) {
    let mut right = rect.right() - LEGEND_EDGE;
    for (look, key) in LEGEND_ENTRIES {
        let galley = legend_label(ui, key);
        right -= galley.size().x;
        ui.painter().galley(
            pos2(right, rect.center().y - galley.size().y / 2.0),
            galley,
            pal().muted,
        );
        right -= LEGEND_SWATCH;
        let swatch = Rect::from_min_size(pos2(right, rect.center().y - 6.0), vec2(14.0, 12.0));
        let color = match look {
            Look::Changed => pal().blue,
            Look::Added => pal().green,
            Look::Deleted => pal().muted,
            Look::Conflict => pal().error,
        };
        ui.painter().rect_filled(swatch, 3, tint(color, 0.6));
        right -= LEGEND_GAP;
    }
}

fn headers(ui: &mut Ui, editor: &Editor, path: &Path, labels: &Labels) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADERS), Sense::hover());
    for (column, area) in columns::areas(rect, editor.show_base) {
        let (dot, title, note) = match column {
            Column::Base => (
                pal().muted,
                t!("conflicts.base").into_owned(),
                t!("conflicts.note.base").into_owned(),
            ),
            Column::Local => (
                pal().accent,
                Labels::title(&t!("conflicts.local"), &labels.local),
                Labels::note(&labels.local_hash),
            ),
            Column::Result => (
                pal().green,
                t!("conflicts.result").into_owned(),
                t!("conflicts.note.result", name = crate::name(path)).into_owned(),
            ),
            Column::Incoming => (
                pal().purple,
                Labels::title(&t!("conflicts.incoming"), &labels.incoming),
                Labels::note(&labels.incoming_hash),
            ),
        };
        header(ui, area, dot, &title, &note);
    }
}

fn header(ui: &Ui, area: Rect, dot: Color32, title: &str, note: &str) {
    let x = area.left() + 8.0;
    ui.painter()
        .circle_filled(pos2(x + 4.0, area.top() + 14.0), 4.0, dot);
    text_at(
        ui,
        x + 16.0,
        area.top() + 14.0,
        &shorten(title, area.width() / 7.5),
        FontId::proportional(13.0),
        pal().ink,
    );
    text_at(
        ui,
        x + 16.0,
        area.top() + 31.0,
        &shorten(note, area.width() / 6.5),
        FontId::proportional(11.5),
        pal().muted,
    );
}

fn footer(ui: &mut Ui, editor: &Editor, clicks: &mut Vec<Click>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOTER), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().side);
    footer_buttons(
        ui,
        rect,
        &t!("conflicts.footer.hint"),
        [
            (
                t!("conflicts.accept_left"),
                MenuIcon::PullRight,
                Some(Click::Accept(Side::Local)),
            ),
            (
                t!("conflicts.accept_right"),
                MenuIcon::PullLeft,
                Some(Click::Accept(Side::Incoming)),
            ),
        ],
        editor.merge.unresolved_count() == 0,
        clicks,
    );
}

/// The footer both screens share: an explanation on the left, secondary buttons and Apply.
pub(super) fn footer_buttons(
    ui: &mut Ui,
    rect: Rect,
    hint: &str,
    secondary: impl IntoIterator<Item = (std::borrow::Cow<'static, str>, MenuIcon, Option<Click>)>,
    can_apply: bool,
    clicks: &mut Vec<Click>,
) {
    let y = rect.center().y;
    // The information mark.
    let mark = pos2(rect.left() + 24.0, y);
    ui.painter()
        .circle_stroke(mark, 6.5, Stroke::new(1.2_f32, pal().muted));
    ui.painter().line_segment(
        [mark + vec2(0.0, -0.5), mark + vec2(0.0, 3.0)],
        Stroke::new(1.3_f32, pal().muted),
    );
    ui.painter()
        .circle_filled(mark + vec2(0.0, -3.2), 0.9, pal().muted);
    let mut right = rect.right() - 14.0;
    let mut place = |ui: &mut Ui, button: ActionButton, id: egui::Id| {
        let size = vec2(button.width(ui).ceil(), control::HEIGHT);
        let place = Rect::from_min_size(pos2(right - size.x, y - size.y / 2.0), size);
        right = place.left() - control::GAP;
        button.show_at(ui, id, place).clicked()
    };
    let apply = ActionButton::primary(t!("conflicts.apply")).icon(MenuIcon::Check);
    let id = ui.make_persistent_id("conflicts-apply");
    if place(ui, apply.enabled(can_apply), id) {
        clicks.push(Click::Save);
    }
    for (label, icon, click) in secondary.into_iter().collect::<Vec<_>>().into_iter().rev() {
        let id = ui.make_persistent_id(("conflicts-footer", label.to_string()));
        if place(ui, ActionButton::secondary(label).icon(icon), id)
            && let Some(click) = click
        {
            clicks.push(click);
        }
    }
    let room = (right - rect.left() - 52.0).max(80.0);
    let galley = ui.painter().layout(
        hint.to_owned(),
        FontId::proportional(12.0),
        pal().muted,
        room,
    );
    ui.painter().galley(
        pos2(rect.left() + 40.0, y - galley.size().y / 2.0),
        galley,
        pal().muted,
    );
}
