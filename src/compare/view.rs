//! The comparison tab's toolbar, the two columns and the choosers of a side.

use super::{Alignment, Cached, Compare, Match, Side, Version, align, gaps, line_starts};
use crate::carets::Caret;
use crate::diff_view::bars::{menu_row, whitespace_picker};
use crate::diff_view::{Colors, Icon, pill, pill_width};
use crate::ui::editor::{
    Edit, Highlight, Look, Margin, Place, Ready, Source, TEXT_INSET, carried, refresh_folds,
    set_editor_selection, view_id,
};
use crate::undo::Snapshot;
use crate::{App, Context, FontId, RichText, Stroke, Ui, chrome, git, pal};
use egui::{Align2, Rect, Sense, pos2, vec2};
use neruvik_editor::gutter::{Decoration, Extent, Fill, LineRows, TextArea};
use neruvik_editor::spacing::{Gap, Spacing};
use std::hash::{Hash, Hasher};
use std::ops::Range;

const ROW: f32 = 20.0;
const GUTTER: f32 = 116.0;
/// Points between the edge of a side and its text.
const TEXT_LEFT: f32 = 10.0;

/// The branch or commit list opened from a side's menu.
pub(super) struct Chooser {
    side: Side,
    commits: bool,
    filter: String,
}

/// What the person did this frame, other than in the editor.
#[derive(Default)]
struct Outcome {
    pick: Option<(Side, Version)>,
    open: Option<(Side, bool)>,
    swap: bool,
    step: Option<isize>,
    stage: bool,
    open_file: bool,
    take: Option<usize>,
    mode: Option<crate::diff_view::Whitespace>,
}

impl App {
    /// The comparison in the editor area.
    pub(crate) fn compare_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let index = self.compared_tab();
        if let Some(index) = index.filter(|_| self.active != index) {
            // What acts on the active document acts on the one that is edited here.
            self.active = Some(index);
            self.reset_suggestions();
        }
        let ready = index.map(|index| (index, self.prepare_editor(ctx, index, Place::Compare)));
        self.sync_compare();
        let Some(mut compare) = self.compare.take() else {
            return;
        };
        compare.editing = index.is_some();
        let dirty = index.is_some_and(|index| self.tabs[index].dirty());
        let staged = self
            .git
            .status
            .as_ref()
            .is_some_and(|status| status.work.iter().any(|ch| ch.path == compare.path));
        let mut outcome = Outcome::default();
        let corner = ui.max_rect().center_top();
        let edit = self.draw_compare(
            ui,
            &mut compare,
            ready.as_ref(),
            (dirty, staged),
            &mut outcome,
        );
        self.compare = Some(compare);
        if let (Some((index, ready)), Some(edit)) = (&ready, edit) {
            if edit.changed {
                // The lines are to be aligned again.
                ctx.request_repaint();
            }
            self.finish_editor(ctx, *index, ready, &edit, corner);
        }
        self.finish_compare(outcome, ctx);
    }

    fn finish_compare(&mut self, outcome: Outcome, ctx: &Context) {
        let Some(compare) = &mut self.compare else {
            return;
        };
        if let Some(mode) = outcome.mode {
            compare.whitespace = mode;
            compare.cache = None;
            self.preferences.diff.whitespace = mode;
        }
        if let Some((side, commits)) = outcome.open {
            compare.chooser = Some(Chooser {
                side,
                commits,
                filter: String::new(),
            });
        }
        if let Some(step) = outcome.step {
            let total = compare.change_count();
            if total > 0 {
                compare.current = compare.current.saturating_add_signed(step).min(total - 1);
                compare.jump = Some(compare.current);
            }
        }
        let path = compare.path.clone();
        if outcome.swap {
            std::mem::swap(&mut compare.left, &mut compare.right);
            self.load_compare(None);
        }
        if let Some((side, version)) = outcome.pick {
            if let Some(compare) = &mut self.compare {
                match side {
                    Side::Left => compare.left = version,
                    Side::Right => compare.right = version,
                }
            }
            self.load_compare(Some(side));
        }
        if let Some(block) = outcome.take {
            self.take_block(block, ctx);
        }
        if outcome.stage {
            let change = git::Change {
                path: path.clone(),
                original: None,
                mark: 'M',
            };
            self.stage_changes(vec![change], ctx);
        }
        if outcome.open_file {
            self.open_tab(&path);
        }
    }

    /// Replaces the lines of a change in the working copy with those of the left side, as one
    /// step to undo.
    fn take_block(&mut self, block: usize, ctx: &Context) {
        let (Some(index), Some(compare)) = (self.compared_tab(), &self.compare) else {
            return;
        };
        let Some(cached) = &compare.cache else {
            return;
        };
        let Some(block) = cached.alignment.blocks.get(block) else {
            return;
        };
        let tab = &self.tabs[index];
        if compare.texts[1] != tab.text {
            // Typed in this very frame: the change is not where it was.
            return;
        }
        let text = super::take_left(&compare.texts[0], &compare.texts[1], block);
        // Undoing it puts the caret where the change comes back.
        let start = cached.starts[1]
            .get(block.right.start)
            .copied()
            .unwrap_or_else(|| tab.text.chars().count());
        let before = Snapshot::new(&tab.text, &[Caret::at(start)]);
        let cursor = carried(tab.view.cursor, &tab.text, &text);
        self.apply_formatted_text(index, text);
        let id = view_id(
            self.workspace.as_ref().map(crate::Workspace::root),
            &self.tabs[index],
        );
        let tab = &mut self.tabs[index];
        tab.undo.checkpoint(&before);
        // The caret stays with its text and out of the way: no jump to it.
        tab.formatted_cursor = None;
        tab.view.cursor = cursor;
        refresh_folds(ctx, id, tab);
        set_editor_selection(ctx, id, &tab.view.folds, cursor, cursor);
        self.focus_editor = true;
        ctx.request_repaint();
    }

    /// The list of branches, tags or commits to pick a side from.
    pub(crate) fn compare_window(&mut self, ctx: &Context) {
        let Some(compare) = &mut self.compare else {
            return;
        };
        let Some(chooser) = &mut compare.chooser else {
            return;
        };
        let mut chosen = None;
        let mut close = false;
        egui::Window::new(if chooser.commits {
            t!("compare.pick_commit")
        } else {
            t!("compare.pick_ref")
        })
        .id(egui::Id::unique("compare_chooser"))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(380.0);
            ui.add(
                crate::theme::input(&mut chooser.filter)
                    .hint_text(t!("compare.filter"))
                    .desired_width(f32::INFINITY),
            );
            let needle = chooser.filter.to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    if chooser.commits {
                        for (hash, subject) in &compare.commits {
                            let hay = format!("{hash} {subject}").to_lowercase();
                            if hay.contains(&needle)
                                && menu_row(
                                    ui,
                                    &subject.chars().take(48).collect::<String>(),
                                    &hash[..hash.len().min(10)],
                                    false,
                                )
                            {
                                chosen = Some((chooser.side, Version::Commit(hash.clone())));
                            }
                        }
                    } else {
                        for name in &compare.branches {
                            if name.to_lowercase().contains(&needle)
                                && menu_row(ui, name, "", false)
                            {
                                chosen = Some((chooser.side, Version::Reference(name.clone())));
                            }
                        }
                    }
                });
            if ui.button(t!("common.cancel")).clicked() {
                close = true;
            }
        });
        if chosen.is_some() || close {
            compare.chooser = None;
        }
        if let Some((side, version)) = chosen {
            match side {
                Side::Left => compare.left = version,
                Side::Right => compare.right = version,
            }
            self.load_compare(Some(side));
        }
    }
}

fn toolbar(ui: &mut Ui, compare: &mut Compare, stageable: bool, outcome: &mut Outcome) {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    let top = bar.center().y - 15.0;
    let mut right = bar.right() - 14.0;
    for (label, icon, key) in [
        (t!("git.diff.open_file"), Icon::Open, "open"),
        (t!("diff.stage_file"), Icon::Plus, "stage"),
    ] {
        if key == "stage" && !stageable {
            continue;
        }
        let width = pill_width(ui, &label) + 6.0;
        let rect = Rect::from_min_size(pos2(right - width, top + 1.0), vec2(width, 28.0));
        right -= width + 8.0;
        if pill(
            ui,
            ui.make_persistent_id(("compare", key)),
            rect,
            &label,
            icon,
        ) {
            if key == "open" {
                outcome.open_file = true;
            } else {
                outcome.stage = true;
            }
        }
    }
    right -= 6.0;
    counter(ui, compare, &mut right, top, outcome);
    // What is left of the bar is shared by the two version menus and the whitespace menu.
    let start = bar.left() + 14.0;
    let room = (right - start - 16.0 - 26.0 - 3.0 * 8.0).max(150.0);
    let each = (room / 3.0).clamp(60.0, 260.0);
    let mut x = start;
    for side in [Side::Left, Side::Right] {
        if side == Side::Right {
            let swap = Rect::from_min_size(pos2(x, top), vec2(26.0, 30.0));
            let response = ui.interact(swap, ui.make_persistent_id("compare-swap"), Sense::click());
            let tone = if response.hovered() {
                pal().ink
            } else {
                pal().muted
            };
            ui.painter().text(
                swap.center(),
                Align2::CENTER_CENTER,
                "\u{21c4}",
                FontId::proportional(15.0),
                tone,
            );
            if response.clicked() {
                outcome.swap = true;
            }
            x += 32.0;
        }
        x = version_picker(ui, compare, side, x, top, each, outcome) + 8.0;
    }
    let mut mode = compare.whitespace;
    whitespace_picker(ui, pos2(x, top), each, &mut mode, None, None);
    if mode != compare.whitespace {
        outcome.mode = Some(mode);
    }
    x += each.min(190.0) + 8.0;
    if compare.editable() {
        let room = right - x - 16.0;
        if room > 160.0 {
            let rect = Rect::from_min_max(pos2(x, top), pos2(right - 16.0, top + 30.0));
            ui.painter().rect(
                rect,
                8,
                pal().card,
                Stroke::new(1.0_f32, pal().line),
                egui::StrokeKind::Inside,
            );
            ui.painter().with_clip_rect(rect.shrink(4.0)).text(
                pos2(rect.left() + 10.0, rect.center().y),
                Align2::LEFT_CENTER,
                format!("\u{bb}  {}", t!("compare.hint")),
                FontId::proportional(12.0),
                pal().muted,
            );
        }
    }
}

fn version_picker(
    ui: &mut Ui,
    compare: &Compare,
    side: Side,
    x: f32,
    top: f32,
    most: f32,
    outcome: &mut Outcome,
) -> f32 {
    let version = if side == Side::Left {
        &compare.left
    } else {
        &compare.right
    };
    let which = if side == Side::Left {
        t!("compare.left")
    } else {
        t!("compare.right")
    };
    let text = format!("{which}  {}", version.name(&compare.head));
    let width = ui
        .painter()
        .layout_no_wrap(text.clone(), FontId::proportional(12.5), pal().ink)
        .size()
        .x
        + 50.0;
    let width = width.min(most);
    let rect = Rect::from_min_size(pos2(x, top), vec2(width, 30.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let id = if side == Side::Left {
        "compare-left"
    } else {
        "compare-right"
    };
    chrome::picker(&mut child, id, width, &text, None, |ui| {
        ui.set_min_width(260.0);
        ui.label(
            RichText::new(t!("compare.menu_title").to_uppercase())
                .size(11.0)
                .color(pal().muted),
        );
        let mut entries = vec![
            (Version::Head, t!("compare.head"), t!("compare.head_hint")),
            (
                Version::Index,
                t!("diff.side.index"),
                t!("compare.index_hint"),
            ),
            (
                Version::Previous,
                t!("compare.previous"),
                t!("compare.previous_hint"),
            ),
        ];
        if side == Side::Right {
            entries.push((Version::Work, t!("compare.work"), t!("compare.work_hint")));
        }
        for (entry, title, hint) in entries {
            if menu_row(ui, &title, &hint, *version == entry) {
                outcome.pick = Some((side, entry));
            }
        }
        if menu_row(
            ui,
            &t!("compare.reference"),
            &t!("compare.reference_hint"),
            matches!(version, Version::Reference(_)),
        ) {
            outcome.open = Some((side, false));
        }
        if menu_row(
            ui,
            &t!("compare.commit"),
            &t!("compare.commit_hint"),
            matches!(version, Version::Commit(_)),
        ) {
            outcome.open = Some((side, true));
        }
    });
    rect.right()
}

fn counter(ui: &mut Ui, compare: &Compare, right: &mut f32, top: f32, outcome: &mut Outcome) {
    let total = compare.change_count();
    if total == 0 {
        return;
    }
    for (direction, up) in [(1_isize, false), (-1, true)] {
        let rect = Rect::from_min_size(pos2(*right - 30.0, top), vec2(30.0, 30.0));
        *right -= 36.0;
        let enabled = if up {
            compare.current > 0
        } else {
            compare.current + 1 < total
        };
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("compare-step", up)),
            Sense::click(),
        );
        let fill = if response.hovered() && enabled {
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
        let color = if enabled {
            pal().ink
        } else {
            pal().muted.gamma_multiply(0.5)
        };
        let c = rect.center();
        let points = if up {
            vec![c + vec2(-4.0, 2.0), c + vec2(0.0, -2.0), c + vec2(4.0, 2.0)]
        } else {
            vec![
                c + vec2(-4.0, -2.0),
                c + vec2(0.0, 2.0),
                c + vec2(4.0, -2.0),
            ]
        };
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(1.5_f32, color)));
        if response.clicked() && enabled {
            outcome.step = Some(direction);
        }
    }
    let label = format!("{} {} / {total}", t!("diff.change"), compare.current + 1);
    let galley = ui
        .painter()
        .layout_no_wrap(label, FontId::proportional(12.5), pal().muted);
    *right -= galley.size().x + 2.0;
    ui.painter().galley(
        pos2(*right, top + 15.0 - galley.size().y / 2.0),
        galley,
        pal().muted,
    );
}

fn labels(ui: &mut Ui, compare: &Compare, dirty: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let half = (rect.width() - GUTTER) / 2.0;
    let pieces = [
        (
            rect.left() + 14.0,
            compare.left.name(&compare.head),
            compare.left.note(),
        ),
        (
            rect.left() + half + GUTTER + 10.0,
            compare.right.name(&compare.head),
            if compare.editable() && dirty {
                format!("{} \u{b7} {}", compare.right.note(), t!("compare.unsaved"))
            } else {
                compare.right.note()
            },
        ),
    ];
    for (x, name, note) in pieces {
        let galley = ui
            .painter()
            .layout_no_wrap(name, FontId::proportional(12.0), pal().ink);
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

fn ensure_alignment(compare: &mut Compare) {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    compare.texts[0].hash(&mut hasher);
    compare.texts[1].hash(&mut hasher);
    let key = (hasher.finish(), 0, compare.whitespace, 0);
    if compare.cache.as_ref().is_some_and(|cache| cache.key == key) {
        return;
    }
    let alignment = align(&compare.texts[0], &compare.texts[1], compare.whitespace);
    compare.current = compare
        .current
        .min(alignment.blocks.len().saturating_sub(1));
    compare.cache = Some(Cached {
        key,
        gaps: [Side::Left, Side::Right].map(|side| gaps(&alignment, side, ROW)),
        starts: [0, 1].map(|side| line_starts(&compare.texts[side])),
        alignment,
    });
}

fn fill(kind: Match, side: Side, colors: &Colors) -> Option<egui::Color32> {
    match (kind, side) {
        (Match::Same, _) => None,
        (Match::Changed, _) => Some(colors.changed),
        (Match::Removed, Side::Left) | (Match::Added, Side::Right) => {
            Some(if kind == Match::Added {
                colors.added
            } else {
                colors.removed
            })
        }
        _ => Some(colors.filler),
    }
}

/// A side that is only read: its colored text and the layout with the gaps.
#[derive(Default)]
pub(super) struct Pane {
    highlight: Highlight,
    spacing: Spacing,
}

impl Pane {
    /// Draws the text in `area`, over the marks of its changed words.
    fn paint(
        &mut self,
        ui: &Ui,
        area: Rect,
        (text, source): (&str, &Source<'_>),
        gaps: &[Gap],
        words: &[Decoration],
    ) {
        let galley = self.highlight.galley(ui, text, source);
        let galley = self.spacing.apply(&galley, gaps);
        let origin = pos2(area.left() + TEXT_LEFT, area.top());
        let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        let style = crate::gutter::style(source.font.clone(), ROW);
        let lines = TextArea {
            galley: &galley,
            origin,
            rows: &LineRows::new(&galley, ROW),
            band: area.x_range(),
        };
        for word in words {
            painter.add(word.shape(&style, &lines));
        }
        painter.galley(origin, galley, pal().ink);
    }
}

/// The marks behind the changed words of the rows in view.
fn word_marks(
    cached: &Cached,
    side: Side,
    text: &str,
    rows: Range<usize>,
    color: egui::Color32,
) -> Vec<Decoration> {
    let starts = &cached.starts[side as usize];
    let lines: Vec<&str> = text.split('\n').collect();
    let mut marks = Vec::new();
    for row in &cached.alignment.rows[rows] {
        let Some(line) = row.line(side) else {
            continue;
        };
        for word in row.words(side) {
            let (Some(before), Some(marked)) =
                (lines[line].get(..word.start), lines[line].get(word.clone()))
            else {
                continue;
            };
            let start = starts[line] + before.chars().count();
            marks.push(Decoration {
                extent: Extent::Text(start..start + marked.chars().count()),
                fill: Fill::Solid(color),
            });
        }
    }
    marks
}

impl App {
    /// Draws the comparison; what was done in the editor of the right side, when there is one.
    fn draw_compare(
        &mut self,
        ui: &mut Ui,
        compare: &mut Compare,
        ready: Option<&(usize, Ready)>,
        (dirty, stageable): (bool, bool),
        outcome: &mut Outcome,
    ) -> Option<Edit> {
        toolbar(ui, compare, stageable, outcome);
        labels(ui, compare, dirty);
        if let Some(error) = compare.error.clone() {
            ui.add_space(12.0);
            ui.label(RichText::new(error).color(pal().error));
            return None;
        }
        ensure_alignment(compare);
        let cached = compare.cache.take()?;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("compare-scroll")
            .auto_shrink([false, false]);
        if let Some(block) = compare.jump.take()
            && let Some(block) = cached.alignment.blocks.get(block)
        {
            scroll =
                scroll.vertical_scroll_offset((block.first_row as f32 * ROW - 2.0 * ROW).max(0.0));
        }
        let edit = scroll
            .show(ui, |ui| {
                self.compared_sides(ui, compare, &cached, ready, outcome)
            })
            .inner;
        compare.cache = Some(cached);
        edit
    }

    fn compared_sides(
        &mut self,
        ui: &mut Ui,
        compare: &mut Compare,
        cached: &Cached,
        ready: Option<&(usize, Ready)>,
        outcome: &mut Outcome,
    ) -> Option<Edit> {
        let alignment = &cached.alignment;
        let total = alignment.rows.len() as f32 * ROW;
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), total.max(ROW)), Sense::hover());
        let half = (rect.width() - GUTTER) / 2.0;
        let left = Rect::from_min_size(rect.min, vec2(half, rect.height()));
        let gutter =
            Rect::from_min_size(pos2(left.right(), rect.top()), vec2(GUTTER, rect.height()));
        let right =
            Rect::from_min_size(pos2(gutter.right(), rect.top()), vec2(half, rect.height()));
        let clip = ui.clip_rect();
        let first = row_at((clip.top() - rect.top()) / ROW).min(alignment.rows.len());
        let last =
            row_at(((clip.bottom() - rect.top()) / ROW).ceil()).clamp(first, alignment.rows.len());
        let colors = Colors::compare();
        let marks = [
            (Side::Left, colors.word_removed),
            (Side::Right, colors.word_added),
        ]
        .map(|(side, color)| {
            let text = &compare.texts[side as usize];
            word_marks(cached, side, text, first..last, color)
        });
        let ctx = PaintCtx {
            colors,
            alignment,
            current: compare.current,
        };
        for index in first..last {
            paint_row(ui, &ctx, index, [left, gutter, right]);
        }
        outcome.take = arrows(
            ui,
            &ctx,
            first..last,
            gutter,
            rect.top(),
            compare.editable(),
        );
        let font = FontId::monospace(13.0);
        let source = self.code_source(&compare.path, &font, ROW);
        let texts = &compare.texts;
        let [left_pane, right_pane] = &mut compare.panes;
        left_pane.paint(ui, left, (&texts[0], &source), &cached.gaps[0], &marks[0]);
        let Some((index, ready)) = ready else {
            right_pane.paint(ui, right, (&texts[1], &source), &cached.gaps[1], &marks[1]);
            return None;
        };
        let look = Look {
            font,
            row_height: ROW,
            margin: Margin::None,
            current_line: false,
            wrap: false,
            gaps: &cached.gaps[1],
            decorations: &marks[1],
        };
        let start = right.min + vec2(TEXT_LEFT, 0.0) - TEXT_INSET;
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(start, right.max)));
        child.set_clip_rect(right.intersect(clip));
        Some(
            child
                .horizontal_top(|ui| self.draw_editor(ui, *index, ready, &look))
                .inner,
        )
    }
}

struct PaintCtx<'a> {
    colors: Colors,
    alignment: &'a Alignment,
    current: usize,
}

fn paint_row(ui: &Ui, ctx: &PaintCtx<'_>, index: usize, [left, gutter, right]: [Rect; 3]) {
    let row = &ctx.alignment.rows[index];
    let y = left.top() + index as f32 * ROW;
    let band = |area: Rect| Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), ROW));
    let (lfill, rfill) = (
        fill(row.kind, Side::Left, &ctx.colors),
        fill(row.kind, Side::Right, &ctx.colors),
    );
    if let Some(color) = lfill {
        ui.painter().rect_filled(band(left), 0.0, color);
    }
    if let Some(color) = rfill {
        ui.painter().rect_filled(band(right), 0.0, color);
    }
    if row.block == Some(ctx.current) && row.block.is_some() {
        let accent = pal().accent;
        let tint = egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 22);
        for area in [left, gutter, right] {
            ui.painter().rect_filled(band(area), 0.0, tint);
        }
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(left.left(), y), vec2(3.0, ROW)),
            0.0,
            accent,
        );
    }
    let half = gutter.width() / 2.0;
    let g = band(gutter);
    if let Some(color) = lfill {
        ui.painter()
            .rect_filled(Rect::from_min_size(g.min, vec2(half, ROW)), 0.0, color);
    }
    if let Some(color) = rfill {
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(g.left() + half, g.top()), vec2(half, ROW)),
            0.0,
            color,
        );
    }
    if let Some(at) = row.left {
        number(ui, g.left() + 42.0, g.center().y, at + 1);
    }
    if let Some(at) = row.right {
        number(ui, g.right() - 12.0, g.center().y, at + 1);
    }
}

fn number(ui: &Ui, right: f32, y: f32, value: usize) {
    ui.painter().text(
        pos2(right, y),
        Align2::RIGHT_CENTER,
        value,
        FontId::monospace(12.0),
        pal().muted,
    );
}

/// The » buttons of the blocks in view. Gives the block whose button was pressed.
fn arrows(
    ui: &mut Ui,
    ctx: &PaintCtx<'_>,
    rows: std::ops::Range<usize>,
    gutter: Rect,
    top: f32,
    editable: bool,
) -> Option<usize> {
    if !editable {
        return None;
    }
    let mut taken = None;
    for (index, block) in ctx.alignment.blocks.iter().enumerate() {
        if !rows.contains(&block.first_row) || block.left.is_empty() {
            continue;
        }
        let y = top + block.first_row as f32 * ROW;
        let rect = Rect::from_center_size(pos2(gutter.center().x, y + ROW / 2.0), vec2(26.0, 16.0));
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("compare-take", index)),
            Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, t!("compare.take").to_string())
        });
        let fill = if response.hovered() {
            pal().accent.gamma_multiply(0.85)
        } else {
            pal().accent
        };
        ui.painter().rect_filled(rect, 4, fill);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "\u{bb}",
            FontId::proportional(13.0),
            pal().on_accent,
        );
        if response.clicked() {
            taken = Some(index);
        }
    }
    taken
}

/// The row a distance in rows from the top falls in, 0 above the top.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a row number of a visible part of a list"
)]
fn row_at(rows: f32) -> usize {
    rows.floor().max(0.0) as usize
}
