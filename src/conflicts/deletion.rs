//! A file that one side deleted and the other changed: git cannot choose, so the person keeps
//! the file or deletes it. Each side says what it did, the deleting commit or the changes since
//! the base.

use super::editor::{bar_start, chip, footer_buttons};
use super::{Click, Info, Labels, fit, shorten};
use crate::diff_view::Icon;
use crate::diff_view::bars::counter;
use crate::git::ago;
use crate::git::operation::{self, Conflict, Conflicted, Versions};
use crate::proposal;
use crate::{Color32, FontId, Path, Stroke, Ui, pal};
use egui::{Align2, Rect, Sense, pos2, vec2};

const BANNER: f32 = 54.0;
const LINKS: f32 = 44.0;
const FOOTER: f32 = 54.0;
const LINE: f32 = 22.0;

/// The commit that last touched the file on a side.
struct Commit {
    hash: String,
    subject: String,
    author: String,
    time: i64,
}

/// A line of the changes since the base.
struct Line {
    sign: char,
    old: Option<usize>,
    new: Option<usize>,
    text: String,
}

/// What one side did to the file.
pub struct Card {
    /// The side still has the file.
    pub present: bool,
    commit: Option<Commit>,
    lines: Vec<Line>,
    added: usize,
    removed: usize,
}

pub struct Deletion {
    pub conflict: Conflicted,
    /// What the person chose: keep (`true`) or delete the file.
    pub choice: Option<bool>,
    pub local: Card,
    pub incoming: Card,
}

impl Deletion {
    pub fn load(
        root: &Path,
        conflict: Conflicted,
        versions: &Versions,
        incoming_rev: &str,
    ) -> Self {
        let base = versions.base.clone().unwrap_or_default();
        let card = |text: &Option<String>, rev: &str| {
            let commit = operation::last_change(root, rev, &conflict.path).map(|parts| Commit {
                hash: parts[0].clone(),
                subject: parts[1].clone(),
                author: parts[2].clone(),
                time: parts[3].parse().unwrap_or(0),
            });
            let (lines, added, removed) = text
                .as_deref()
                .map_or_else(|| (Vec::new(), 0, 0), |text| changes(&base, text));
            Card {
                present: text.is_some(),
                commit,
                lines,
                added,
                removed,
            }
        };
        Self {
            local: card(&versions.local, "HEAD"),
            incoming: card(&versions.incoming, incoming_rev),
            conflict,
            choice: None,
        }
    }

    pub fn chosen(&self) -> bool {
        self.choice.is_some()
    }
}

/// The lines that differ from the base, each with two lines of context.
fn changes(base: &str, text: &str) -> (Vec<Line>, usize, usize) {
    let (old, new): (Vec<&str>, Vec<&str>) = (base.lines().collect(), text.lines().collect());
    let ops = proposal::operations(&old, &new);
    let mut lines = Vec::new();
    let (mut at_old, mut at_new) = (0, 0);
    for op in &ops {
        match op {
            proposal::Op::Same(text) => {
                at_old += 1;
                at_new += 1;
                lines.push(Line {
                    sign: ' ',
                    old: Some(at_old),
                    new: Some(at_new),
                    text: (*text).to_owned(),
                });
            }
            proposal::Op::Removed(text) => {
                at_old += 1;
                lines.push(Line {
                    sign: '-',
                    old: Some(at_old),
                    new: None,
                    text: (*text).to_owned(),
                });
            }
            proposal::Op::Added(text) => {
                at_new += 1;
                lines.push(Line {
                    sign: '+',
                    old: None,
                    new: Some(at_new),
                    text: (*text).to_owned(),
                });
            }
        }
    }
    let added = lines.iter().filter(|line| line.sign == '+').count();
    let removed = lines.iter().filter(|line| line.sign == '-').count();
    let keep: Vec<bool> = (0..lines.len())
        .map(|at| {
            let near = at.saturating_sub(2)..(at + 3).min(lines.len());
            lines[near].iter().any(|line| line.sign != ' ')
        })
        .collect();
    let shown = lines
        .into_iter()
        .zip(keep)
        .filter_map(|(line, keep)| keep.then_some(line))
        .collect();
    (shown, added, removed)
}

pub(super) fn draw(
    ui: &mut Ui,
    deletion: &mut Deletion,
    path: &Path,
    kind: Conflict,
    labels: &Labels,
    info: &Info,
    clicks: &mut Vec<Click>,
) {
    let local_deleted = !deletion.local.present;
    let (deleter, changer) = if local_deleted {
        (&labels.local, &labels.incoming)
    } else {
        (&labels.incoming, &labels.local)
    };
    // The file bar.
    let (rect, x) = bar_start(ui, path);
    let text = t!(
        "conflicts.deletion.chip",
        deleted = deleter,
        modified = changer
    );
    chip(
        ui,
        x,
        rect.center().y,
        &text,
        pal().error.gamma_multiply(0.22),
        pal().error,
    );
    if let Some((at, total)) = info.file {
        let mut right = rect.right() - 14.0;
        let label = format!("{} {at} / {total}", t!("conflicts.counter"));
        if let Some(step) = counter(
            ui,
            &mut right,
            rect.top() + 7.0,
            &label,
            "conflict",
            [at > 1, at < total],
            true,
        ) {
            clicks.push(Click::File(step));
        }
    }
    separator(ui);
    banner(ui, deletion, labels, local_deleted);
    separator(ui);
    let height = (ui.available_height() - LINKS - FOOTER - 1.0).max(120.0);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let cards = area.shrink2(vec2(16.0, 16.0));
    let half = (cards.width() - 16.0) / 2.0;
    let left = Rect::from_min_size(cards.min, vec2(half, cards.height()));
    let right = Rect::from_min_size(
        pos2(left.right() + 16.0, cards.top()),
        vec2(half, cards.height()),
    );
    for (side, rect, card_data, label, hash) in [
        (
            t!("conflicts.local"),
            left,
            &deletion.local,
            &labels.local,
            &labels.local_hash,
        ),
        (
            t!("conflicts.incoming"),
            right,
            &deletion.incoming,
            &labels.incoming,
            &labels.incoming_hash,
        ),
    ] {
        let keep = card_data.present;
        let selected = deletion.choice == Some(keep);
        if card(ui, rect, &side, label, hash, card_data, selected) {
            clicks.push(Click::Choose(keep));
        }
    }
    links(ui, deletion, kind, local_deleted, clicks);
    separator(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOTER), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().side);
    footer_buttons(
        ui,
        rect,
        &t!("conflicts.deletion.hint"),
        [],
        deletion.choice.is_some(),
        clicks,
    );
}

fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().line);
}

fn banner(ui: &mut Ui, deletion: &Deletion, labels: &Labels, local_deleted: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BANNER), Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, pal().amber.gamma_multiply(0.14));
    let hash = |card: &Deletion, local: bool, fallback: &str| {
        let side = if local { &card.local } else { &card.incoming };
        side.commit
            .as_ref()
            .map_or_else(|| fallback.to_owned(), |commit| commit.hash.clone())
    };
    let local_hash = hash(deletion, true, &labels.local_hash);
    let incoming_hash = hash(deletion, false, &labels.incoming_hash);
    let text = if local_deleted {
        t!(
            "conflicts.deletion.hint.local",
            local = labels.local,
            local_hash = local_hash,
            incoming = labels.incoming,
            incoming_hash = incoming_hash
        )
    } else {
        t!(
            "conflicts.deletion.hint.incoming",
            local = labels.local,
            local_hash = local_hash,
            incoming = labels.incoming,
            incoming_hash = incoming_hash
        )
    };
    // A warning triangle.
    let c = pos2(rect.left() + 26.0, rect.center().y);
    let amber = pal().amber;
    ui.painter().add(egui::Shape::closed_line(
        vec![c + vec2(0.0, -7.0), c + vec2(7.5, 6.0), c + vec2(-7.5, 6.0)],
        Stroke::new(1.4_f32, amber),
    ));
    ui.painter().line_segment(
        [c + vec2(0.0, -2.0), c + vec2(0.0, 2.0)],
        Stroke::new(1.4_f32, amber),
    );
    ui.painter().circle_filled(c + vec2(0.0, 4.0), 0.9, amber);
    let galley = ui.painter().layout(
        text.to_string(),
        FontId::proportional(12.5),
        pal().ink,
        rect.width() - 64.0,
    );
    ui.painter().galley(
        pos2(rect.left() + 48.0, rect.center().y - galley.size().y / 2.0),
        galley,
        pal().ink,
    );
}

/// One side's card. Gives whether its button was pressed.
fn card(
    ui: &mut Ui,
    rect: Rect,
    side: &str,
    label: &str,
    hash: &str,
    card: &Card,
    selected: bool,
) -> bool {
    let border = if selected { pal().accent } else { pal().line };
    ui.painter().rect(
        rect,
        10,
        pal().chrome,
        Stroke::new(if selected { 2.0 } else { 1.0 }, border),
        egui::StrokeKind::Inside,
    );
    // The header.
    let tone = if card.present {
        pal().green
    } else {
        pal().error
    };
    let badge = pos2(rect.left() + 30.0, rect.top() + 32.0);
    ui.painter()
        .circle_filled(badge, 16.0, tone.gamma_multiply(0.2));
    file_icon(ui, badge, tone, card.present);
    let title = if card.present {
        t!("conflicts.deletion.keep_title")
    } else {
        t!("conflicts.deletion.delete_title")
    };
    ui.painter().text(
        pos2(rect.left() + 56.0, rect.top() + 24.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(14.0),
        pal().ink,
    );
    let note = if card.present {
        t!("conflicts.deletion.modified")
    } else {
        t!("conflicts.deletion.deleted")
    };
    let sub = if label.is_empty() {
        format!("{side} \u{b7} {note}")
    } else {
        format!("{side} \u{b7} {label} \u{b7} {note}")
    };
    ui.painter().text(
        pos2(rect.left() + 56.0, rect.top() + 42.0),
        Align2::LEFT_CENTER,
        shorten(&sub, rect.width() / 7.0),
        FontId::proportional(12.0),
        pal().muted,
    );
    let body = Rect::from_min_max(
        pos2(rect.left() + 1.0, rect.top() + 64.0),
        pos2(rect.right() - 1.0, rect.bottom() - 62.0),
    );
    ui.painter().rect_filled(body, 0.0, pal().side);
    if card.present {
        modified_body(ui, body, card);
    } else {
        deleted_body(ui, body, label, hash, card);
    }
    button(ui, rect, card.present)
}

fn file_icon(ui: &Ui, at: egui::Pos2, color: Color32, present: bool) {
    let stroke = Stroke::new(1.3_f32, color);
    let page = Rect::from_center_size(at, vec2(11.0, 14.0));
    ui.painter()
        .rect_stroke(page, 2, stroke, egui::StrokeKind::Inside);
    if present {
        ui.painter().add(egui::Shape::line(
            vec![
                at + vec2(-2.5, 0.5),
                at + vec2(-0.5, 2.5),
                at + vec2(3.0, -2.0),
            ],
            stroke,
        ));
    } else {
        ui.painter()
            .line_segment([at + vec2(-2.5, -2.5), at + vec2(2.5, 2.5)], stroke);
        ui.painter()
            .line_segment([at + vec2(-2.5, 2.5), at + vec2(2.5, -2.5)], stroke);
    }
}

fn deleted_body(ui: &Ui, body: Rect, label: &str, _hash: &str, card: &Card) {
    let c = pos2(body.center().x, body.top() + 62.0);
    file_icon(ui, c, pal().muted, false);
    ui.painter().text(
        pos2(body.center().x, body.top() + 92.0),
        Align2::CENTER_CENTER,
        t!("conflicts.deletion.absent", side = label),
        FontId::proportional(12.5),
        pal().muted,
    );
    ui.painter().text(
        pos2(body.left() + 14.0, body.top() + 150.0),
        Align2::LEFT_CENTER,
        t!("conflicts.deletion.why"),
        FontId::proportional(12.0),
        pal().muted,
    );
    commit_lines(ui, body, body.top() + 172.0, card.commit.as_ref());
}

/// The commit's hash, subject, and author with its age.
fn commit_lines(ui: &Ui, body: Rect, top: f32, commit: Option<&Commit>) {
    let Some(commit) = commit else {
        return;
    };
    ui.painter().text(
        pos2(body.left() + 14.0, top),
        Align2::LEFT_CENTER,
        &commit.hash,
        FontId::monospace(12.5),
        pal().accent,
    );
    ui.painter().text(
        pos2(body.left() + 14.0, top + 22.0),
        Align2::LEFT_CENTER,
        shorten(&commit.subject, body.width() / 7.0),
        FontId::proportional(13.0),
        pal().ink,
    );
    ui.painter().text(
        pos2(body.left() + 14.0, top + 42.0),
        Align2::LEFT_CENTER,
        format!("{} \u{b7} {}", commit.author, ago(commit.time)),
        FontId::proportional(12.0),
        pal().muted,
    );
}

fn modified_body(ui: &Ui, body: Rect, card: &Card) {
    ui.painter().text(
        pos2(body.left() + 14.0, body.top() + 18.0),
        Align2::LEFT_CENTER,
        t!("conflicts.deletion.since_base"),
        FontId::proportional(12.0),
        pal().muted,
    );
    let minus = format!("\u{2212}{}", card.removed);
    let plus = format!("+{}", card.added);
    let mut right = body.right() - 14.0;
    for (text, color) in [(minus, pal().error), (plus, pal().green)] {
        let galley = ui
            .painter()
            .layout_no_wrap(text, FontId::monospace(12.0), color);
        right -= galley.size().x;
        ui.painter().galley(
            pos2(right, body.top() + 18.0 - galley.size().y / 2.0),
            galley,
            color,
        );
        right -= 10.0;
    }
    let room = fit((body.height() - 120.0) / LINE, 1.0);
    let mut y = body.top() + 36.0;
    let clip = Rect::from_min_max(
        pos2(body.left() + 8.0, body.top()),
        pos2(body.right() - 8.0, body.bottom()),
    );
    for line in card.lines.iter().take(room) {
        let band = Rect::from_min_size(pos2(body.left() + 8.0, y), vec2(body.width() - 16.0, LINE));
        match line.sign {
            '-' => {
                ui.painter()
                    .rect_filled(band, 0.0, pal().error.gamma_multiply(0.26));
            }
            '+' => {
                ui.painter()
                    .rect_filled(band, 0.0, pal().green.gamma_multiply(0.24));
            }
            _ => {}
        }
        let number = line
            .new
            .or(line.old)
            .map_or_else(String::new, |n| n.to_string());
        let painter = ui.painter().with_clip_rect(clip);
        painter.text(
            pos2(band.left() + 24.0, band.center().y),
            Align2::RIGHT_CENTER,
            number,
            FontId::monospace(12.0),
            pal().muted,
        );
        let sign_color = match line.sign {
            '-' => pal().error,
            '+' => pal().green,
            _ => pal().muted,
        };
        painter.text(
            pos2(band.left() + 34.0, band.center().y),
            Align2::LEFT_CENTER,
            line.sign,
            FontId::monospace(12.5),
            sign_color,
        );
        painter.text(
            pos2(band.left() + 52.0, band.center().y),
            Align2::LEFT_CENTER,
            &line.text,
            FontId::monospace(12.5),
            pal().ink,
        );
        y += LINE;
    }
    commit_lines(ui, body, y + 24.0, card.commit.as_ref());
}

/// The button at the foot of a card: delete or keep.
fn button(ui: &mut Ui, card: Rect, keep: bool) -> bool {
    let rect = Rect::from_min_size(
        pos2(card.left() + 14.0, card.bottom() - 50.0),
        vec2(card.width() - 28.0, 38.0),
    );
    let label = if keep {
        t!("conflicts.deletion.keep")
    } else {
        t!("conflicts.deletion.delete")
    };
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("conflict-choice", keep)),
        Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.to_string()));
    if keep {
        let fill = if response.hovered() {
            pal().accent.gamma_multiply(0.9)
        } else {
            pal().accent
        };
        ui.painter().rect_filled(rect, 8, fill);
    } else {
        let fill = if response.hovered() {
            pal().error.gamma_multiply(0.15)
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect(
            rect,
            8,
            fill,
            Stroke::new(1.0_f32, pal().error),
            egui::StrokeKind::Inside,
        );
    }
    let ink = if keep { pal().on_accent } else { pal().error };
    let width = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(13.0), ink)
        .size()
        .x;
    let x = rect.center().x - f32::midpoint(width, 22.0);
    if keep {
        file_icon(ui, pos2(x + 6.0, rect.center().y), ink, true);
    } else {
        Icon::Trash.paint(ui, pos2(x + 6.0, rect.center().y), ink);
    }
    ui.painter().text(
        pos2(x + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        &label,
        FontId::proportional(13.0),
        ink,
    );
    response.clicked()
}

fn links(
    ui: &mut Ui,
    deletion: &Deletion,
    kind: Conflict,
    local_deleted: bool,
    clicks: &mut Vec<Click>,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINKS), Sense::hover());
    let _ = deletion;
    let compare = if local_deleted {
        t!("conflicts.link.compare_incoming")
    } else {
        t!("conflicts.link.compare_local")
    };
    let untracked = if kind == Conflict::DeletedByUs {
        t!("conflicts.link.untracked_deleted")
    } else {
        t!("conflicts.link.untracked_local")
    };
    let entries = [
        (t!("conflicts.link.base"), Click::OpenBase),
        (compare, Click::CompareBase),
        (untracked, Click::KeepUntracked),
    ];
    let mut x = rect.left() + 16.0;
    for (label, click) in entries {
        let galley = ui.painter().layout_no_wrap(
            label.to_string(),
            FontId::proportional(12.5),
            pal().accent,
        );
        let area =
            Rect::from_min_size(pos2(x, rect.center().y - 12.0), vec2(galley.size().x, 24.0));
        let response = ui.interact(
            area,
            ui.make_persistent_id(("conflict-link", label.to_string())),
            Sense::click(),
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, label.to_string()));
        let color = if response.hovered() {
            pal().ink
        } else {
            pal().accent
        };
        ui.painter().galley(
            pos2(area.left(), rect.center().y - galley.size().y / 2.0),
            ui.painter()
                .layout_no_wrap(label.to_string(), FontId::proportional(12.5), color),
            color,
        );
        x = area.right() + 16.0;
        if response.clicked() {
            clicks.push(click);
        }
    }
}
