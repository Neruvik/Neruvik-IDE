//! The 3-way merge editor: its bars around the texts of [`columns`](super::columns).

use super::columns::{self, Editor};
use super::{Click, Info, Labels, shorten};
use crate::diff_view::Icon;
use crate::diff_view::bars::{counter, whitespace_picker};
use crate::merge::{Column, Look, Side, Which};
use crate::{App, Color32, FontId, Path, Stroke, Ui, pal};
use egui::{Align2, Rect, Sense, pos2, vec2};

const BAR: f32 = 44.0;
const OPTIONS: f32 = 42.0;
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

/// A rounded label such as the counts next to the file name.
pub(super) fn chip(ui: &Ui, x: f32, y: f32, value: &str, fill: Color32, ink: Color32) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(value.to_owned(), FontId::proportional(11.5), ink);
    let rect = Rect::from_min_size(pos2(x, y - 10.0), vec2(galley.size().x + 16.0, 20.0));
    ui.painter().rect_filled(rect, 10, fill);
    ui.painter().galley(
        pos2(rect.left() + 8.0, y - galley.size().y / 2.0),
        galley,
        ink,
    );
    rect.width()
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
    let after = x + chip(ui, x, rect.center().y, &stats, pal().soft_line, pal().ink) + 8.0;
    if info.agent_available {
        agent_pill(ui, pos2(after, rect.center().y - 14.0), info, clicks);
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

/// The button that has the agent resolve the file.
fn agent_pill(ui: &mut Ui, at: egui::Pos2, info: &Info, clicks: &mut Vec<Click>) {
    let label = t!("conflicts.agent");
    let width = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), pal().ink)
        .size()
        .x
        + 28.0;
    let rect = Rect::from_min_size(at, vec2(width, 28.0));
    let response = ui.interact(
        rect,
        ui.make_persistent_id("conflicts-agent"),
        Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, info.agent_idle, label.to_string())
    });
    let fill = if response.hovered() {
        pal().hover
    } else {
        pal().card
    };
    ui.painter().rect(
        rect,
        6,
        fill,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
    let ink = if info.agent_idle {
        pal().ink
    } else {
        pal().muted
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        &label,
        FontId::proportional(12.5),
        ink,
    );
    if response
        .on_hover_text(t!("conflicts.agent.tooltip"))
        .clicked()
        && info.agent_idle
    {
        clicks.push(Click::Agent);
    }
}

fn options_bar(ui: &mut Ui, editor: &mut Editor, clicks: &mut Vec<Click>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), OPTIONS), Sense::hover());
    let top = rect.top() + 6.0;
    let mut x = rect.left() + 14.0;
    // Apply non-conflicting changes.
    let label = t!("conflicts.apply_plain");
    let width = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), pal().ink)
        .size()
        .x
        + 62.0;
    let apply = Rect::from_min_size(pos2(x, top), vec2(width, 30.0));
    let response = ui.interact(
        apply,
        ui.make_persistent_id("conflicts-apply-plain"),
        Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.to_string()));
    let open = editor.merge.open_plain_count(Which::All);
    let fill = if response.hovered() {
        pal().active.gamma_multiply(1.25)
    } else {
        pal().active
    };
    ui.painter().rect(
        apply,
        6,
        fill,
        Stroke::new(1.0_f32, pal().accent_line),
        egui::StrokeKind::Inside,
    );
    Icon::Check.paint(
        ui,
        pos2(apply.left() + 16.0, apply.center().y),
        pal().active_ink,
    );
    ui.painter().text(
        pos2(apply.left() + 30.0, apply.center().y),
        Align2::LEFT_CENTER,
        &label,
        FontId::proportional(12.5),
        pal().active_ink,
    );
    chevron_down(
        ui,
        pos2(apply.right() - 13.0, apply.center().y),
        pal().active_ink,
    );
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
                if ui.add_enabled(count > 0, egui::Button::new(text)).clicked() {
                    clicks.push(Click::ApplyPlain(which));
                }
            }
        });
    let _ = open;
    x = apply.right() + 8.0;
    // Show base.
    let label = t!("conflicts.show_base");
    let width = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), pal().ink)
        .size()
        .x
        + 46.0;
    let base = Rect::from_min_size(pos2(x, top), vec2(width, 30.0));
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
    if response.clicked() {
        clicks.push(Click::ToggleBase);
    }
    x = base.right() + 8.0;
    // Whitespace.
    let mut mode = editor.merge.mode();
    whitespace_picker(ui, pos2(x, top), 220.0, &mut mode, None, None);
    if mode != editor.merge.mode() {
        clicks.push(Click::Whitespace(mode));
    }
    legend(ui, rect);
}

fn chevron_down(ui: &Ui, at: egui::Pos2, color: Color32) {
    ui.painter().add(egui::Shape::line(
        vec![
            at + vec2(-3.5, -1.5),
            at + vec2(0.0, 2.0),
            at + vec2(3.5, -1.5),
        ],
        Stroke::new(1.3_f32, color),
    ));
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

/// The colours of the legend, from the right edge.
fn legend(ui: &Ui, rect: Rect) {
    let mut right = rect.right() - 16.0;
    for (look, key) in [
        (Look::Conflict, "conflicts.legend.conflict"),
        (Look::Deleted, "conflicts.legend.deleted"),
        (Look::Added, "conflicts.legend.added"),
        (Look::Changed, "conflicts.legend.changed"),
    ] {
        let label = t!(key);
        let galley =
            ui.painter()
                .layout_no_wrap(label.to_string(), FontId::proportional(12.0), pal().muted);
        right -= galley.size().x;
        ui.painter().galley(
            pos2(right, rect.center().y - galley.size().y / 2.0),
            galley,
            pal().muted,
        );
        right -= 20.0;
        let swatch = Rect::from_min_size(pos2(right, rect.center().y - 6.0), vec2(14.0, 12.0));
        let color = match look {
            Look::Changed => pal().blue,
            Look::Added => pal().green,
            Look::Deleted => pal().muted,
            Look::Conflict => pal().error,
        };
        ui.painter().rect_filled(swatch, 3, tint(color, 0.6));
        right -= 12.0;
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
                Icon::PullRight,
                Some(Click::Accept(Side::Local)),
            ),
            (
                t!("conflicts.accept_right"),
                Icon::Pull,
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
    secondary: impl IntoIterator<Item = (std::borrow::Cow<'static, str>, Icon, Option<Click>)>,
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
    let apply_label = t!("conflicts.apply");
    let width = button_width(ui, &apply_label);
    let apply = Rect::from_min_size(pos2(right - width, y - 15.0), vec2(width, 30.0));
    right = apply.left() - 8.0;
    let response = ui.interact(
        apply,
        ui.make_persistent_id("conflicts-apply"),
        Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, can_apply, apply_label.to_string())
    });
    let (fill, ink) = if can_apply {
        (
            if response.hovered() {
                pal().accent.gamma_multiply(0.9)
            } else {
                pal().accent
            },
            pal().on_accent,
        )
    } else {
        (pal().active, pal().active_ink.gamma_multiply(0.75))
    };
    ui.painter().rect_filled(apply, 6, fill);
    Icon::Check.paint(ui, pos2(apply.left() + 16.0, y), ink);
    ui.painter().text(
        pos2(apply.left() + 30.0, y),
        Align2::LEFT_CENTER,
        &apply_label,
        FontId::proportional(12.5),
        ink,
    );
    if response.clicked() && can_apply {
        clicks.push(Click::Save);
    }
    for (label, icon, click) in secondary.into_iter().collect::<Vec<_>>().into_iter().rev() {
        let width = button_width(ui, &label);
        let rect2 = Rect::from_min_size(pos2(right - width, y - 15.0), vec2(width, 30.0));
        right = rect2.left() - 8.0;
        let response = ui.interact(
            rect2,
            ui.make_persistent_id(("conflicts-footer", label.to_string())),
            Sense::click(),
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.to_string()));
        let fill = if response.hovered() {
            pal().hover
        } else {
            pal().card
        };
        ui.painter().rect(
            rect2,
            6,
            fill,
            Stroke::new(1.0_f32, pal().line),
            egui::StrokeKind::Inside,
        );
        icon.paint(ui, pos2(rect2.left() + 16.0, y), pal().ink);
        ui.painter().text(
            pos2(rect2.left() + 30.0, y),
            Align2::LEFT_CENTER,
            &label,
            FontId::proportional(12.5),
            pal().ink,
        );
        if response.clicked()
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

fn button_width(ui: &Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), pal().ink)
        .size()
        .x
        + 46.0
}
