//! The comparison tab: its toolbar, the names above the sides and the choosers of a side.

use super::sides::{Button, Shown, Sides, TAKE};
use super::{Compare, Side, Version};
use crate::button::{ActionButton, IconButton};
use crate::carets::Caret;
use crate::chrome::text_cell;
use crate::dialog::{self, Surface};
use crate::diff_view::bars::{self, menu_row, whitespace_picker};
use crate::drop_down::MenuField;
use crate::list_row::ListRow;
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::{control, row, text};
use crate::ui::editor::{
    Edit, Place, Ready, carried, outline_match, refresh_folds, set_editor_selection, view_id,
};
use crate::ui::menu_icons::MenuIcon;
use crate::undo::Snapshot;
use crate::{App, Context, FontId, RichText, Stroke, Ui, git, pal};
use egui::{Align2, Rect, Sense, Vec2, pos2, vec2};
use neruvik_editor::gutter::ColorRole;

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
        let ready = index.map(|index| (index, self.prepare_compared(ctx, index)));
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

    /// Makes the document of a tab ready to be edited on the right side of a comparison.
    pub(crate) fn prepare_compared(&mut self, ctx: &Context, index: usize) -> Ready {
        // What acts on the active document acts on the one that is edited here, unless the
        // focus is in another pane.
        if self.tool_focused().is_some() {
            self.activate(index);
        }
        self.prepare_editor(ctx, index, Place::Compare)
    }

    fn finish_compare(&mut self, outcome: Outcome, ctx: &Context) {
        let Some(compare) = &mut self.compare else {
            return;
        };
        if let Some(mode) = outcome.mode {
            compare.sides.set_whitespace(mode);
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
            compare.sides.step(step);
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
        if let Some(block) = outcome.take
            && let Some(index) = self.compared_tab()
            && let Some(compare) = self.compare.take()
        {
            self.take_change(&compare.sides, index, block, ctx);
            self.compare = Some(compare);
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

    /// Replaces the lines of a change in the working copy, which is open in this tab and shown
    /// on the right, with those of the left side, as one step to undo.
    pub(crate) fn take_change(
        &mut self,
        sides: &Sides,
        index: usize,
        change: usize,
        ctx: &Context,
    ) {
        let Some((block, start)) = sides.change(change) else {
            return;
        };
        let tab = &self.tabs[index];
        if sides.text(Side::Right) != tab.text {
            // Typed in this very frame: the change is not where it was.
            return;
        }
        let text = super::take_left(sides.text(Side::Left), &tab.text, block);
        // Undoing it puts the caret where the change comes back.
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
        let title = if chooser.commits {
            t!("compare.pick_commit")
        } else {
            t!("compare.pick_ref")
        };
        let surface = Surface::new("compare_chooser", 420.0).name(title.clone());
        let answer = surface.show(ctx, None, |ui, form| {
            dialog::heading(ui, &title);
            ui.add_space(8.0);
            let filter = TextField::search(&mut chooser.filter).hint(t!("compare.filter"));
            form.first(&ui.add(filter));
            ui.add_space(4.0);
            let needle = chooser.filter.to_lowercase();
            let matches = |text: &str| text.to_lowercase().contains(&needle);
            let mut chosen = None;
            let list = egui::ScrollArea::vertical().max_height(280.0);
            list.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if chooser.commits {
                    // Read each time: the history can still be loading when the tab opens.
                    for commit in self.git.history.iter().map(|row| &row.commit) {
                        let (hash, subject) = (&commit.hash, &commit.subject);
                        if matches(&format!("{hash} {subject}")) && commit_row(ui, subject, hash) {
                            chosen = Some(Some(Version::Commit(hash.clone())));
                        }
                    }
                } else {
                    for name in &compare.branches {
                        let font = FontId::proportional(text::BODY);
                        let look = ListRow::new().height(row::NORMAL);
                        if matches(name) && look.line(ui, name, font, row::PADDING).clicked() {
                            chosen = Some(Some(Version::Reference(name.clone())));
                        }
                    }
                }
            });
            dialog::buttons(ui, |ui| {
                let cancel = ActionButton::secondary(t!("common.cancel"));
                if ui.add(cancel).clicked() {
                    chosen = Some(None);
                }
            });
            chosen
        });
        let side = chooser.side;
        if answer.is_some() {
            compare.chooser = None;
        }
        if let Some(Some(version)) = answer {
            match side {
                Side::Left => compare.left = version,
                Side::Right => compare.right = version,
            }
            self.load_compare(Some(side));
        }
    }
}

/// A commit to compare with: its subject, and its short name below.
fn commit_row(ui: &mut Ui, subject: &str, hash: &str) -> bool {
    let look = ListRow::new().height(row::TALL);
    let (rect, response) = look.show(ui, subject);
    let room = (
        rect.left() + row::PADDING,
        rect.width() - 2.0 * row::PADDING,
    );
    let line = |top: f32| Rect::from_min_size(rect.min + vec2(0.0, top), vec2(rect.width(), 18.0));
    let font = FontId::proportional(text::BODY);
    let cut = text_cell(ui, line(5.0), room, (subject, font, look.ink()));
    let hash = &hash[..hash.len().min(10)];
    let font = FontId::monospace(text::SMALL);
    text_cell(ui, line(23.0), room, (hash, font, pal().muted));
    let clicked = response.clicked();
    if cut {
        response.on_hover_text(subject);
    }
    clicked
}

fn toolbar(ui: &mut Ui, compare: &mut Compare, stageable: bool, outcome: &mut Outcome) {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    let top = bar.center().y - 15.0;
    let mut right = bar.right() - 14.0;
    for (label, icon, key) in [
        (t!("git.diff.open_file"), MenuIcon::OpenElsewhere, "open"),
        (t!("diff.stage_file"), MenuIcon::Plus, "stage"),
    ] {
        if key == "stage" && !stageable {
            continue;
        }
        let id = ui.make_persistent_id(("compare", key));
        let button = bars::tool(label, icon);
        if bars::from_right(ui, &mut right, bar.center().y, button, id).clicked() {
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
    let room = (right - start - 16.0 - 26.0 - 3.0 * 8.0 - bars::COLLAPSE).max(150.0);
    let each = (room / 3.0).clamp(60.0, 260.0);
    let mut x = start;
    for side in [Side::Left, Side::Right] {
        if side == Side::Right {
            let center = pos2(x + 13.0, bar.center().y);
            let place = Rect::from_center_size(center, Vec2::splat(control::TOOLBAR));
            let swap = IconButton::new(MenuIcon::SwapHorizontal, t!("git.compare.swap"));
            let id = ui.make_persistent_id("compare-swap");
            if swap.show_at(ui, id, place).clicked() {
                outcome.swap = true;
            }
            x += 32.0;
        }
        x = version_picker(ui, compare, side, x, top, each, outcome) + 8.0;
    }
    let mut mode = compare.sides.whitespace();
    whitespace_picker(ui, pos2(x, top), each, &mut mode, None, None);
    if mode != compare.sides.whitespace() {
        outcome.mode = Some(mode);
    }
    x += each.min(190.0) + 8.0;
    let mut collapse = compare.sides.collapses();
    let used = bars::collapse_toggle(ui, pos2(x, top), right - x - 16.0, &mut collapse);
    compare.sides.set_collapse(collapse);
    x += used + 8.0;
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
    let width = MenuField::wide(ui, &text).min(most);
    let place = pos2(x, top + 1.0);
    let rect = Rect::from_min_size(place, vec2(width, control::TOOLBAR));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let name = if side == Side::Left {
        t!("compare.left.name")
    } else {
        t!("compare.right.name")
    };
    let field = MenuField {
        name: &name,
        shown: &text,
        width,
    };
    field.show(&mut child, |ui| {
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
    let total = compare.sides.change_count();
    let current = compare.sides.current_change();
    if total == 0 {
        return;
    }
    let label = format!("{} {} / {total}", t!("diff.change"), current + 1);
    let enabled = [current > 0, current + 1 < total];
    if let Some(step) = bars::counter(ui, right, top, &label, "change", enabled, true) {
        outcome.step = Some(step);
    }
}

fn labels(ui: &mut Ui, compare: &Compare, dirty: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let pieces = [
        (
            rect.left() + 14.0,
            compare.left.name(&compare.head),
            compare.left.note(),
        ),
        (
            rect.center().x + 24.0,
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
            Message::error(error).show(ui);
            return None;
        }
        let finds = self.find.open && self.tool_focused().is_some();
        if finds && ready.is_some() {
            self.find_bar(ui);
        }
        let take = Button {
            action: TAKE,
            glyph: "\u{bb}",
            role: ColorRole::Accent,
            tooltip: t!("compare.take").into_owned(),
            additions: false,
            enabled: compare.editable(),
        };
        let shown = Shown {
            path: &compare.path,
            buttons: &[take],
            ready,
            can_open: false,
        };
        let done = self.show_sides(ui, &mut compare.sides, shown);
        outcome.take = done.pressed.map(|(_, change)| change);
        if let Some((index, _)) = ready
            && finds
        {
            outline_match(ui, &self.tabs[*index], &self.find.text);
        }
        done.edit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Commit, layout};
    use egui_kittest::{Harness, kittest::Queryable as _};

    #[test]
    fn a_history_that_loads_late_can_still_be_picked_from() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.compare = Some(Compare {
            chooser: Some(Chooser {
                side: Side::Left,
                commits: true,
                filter: String::new(),
            }),
            ..Compare::default()
        });
        let mut harness = Harness::builder()
            .with_size(vec2(700.0, 500.0))
            .build_ui_state(|ui, app: &mut App| app.compare_window(ui.ctx()), app);
        harness.run();
        assert!(harness.query_by_label("Fix the total").is_none());
        let commit = Commit {
            hash: "0123456789abcdef".into(),
            parents: Vec::new(),
            refs: Vec::new(),
            author: "Ada".into(),
            time: 0,
            subject: "Fix the total".into(),
        };
        harness.state_mut().git.history = layout(vec![commit]);
        harness.run();
        harness.get_by_label("Fix the total").click();
        harness.run();
        let compare = harness.state().compare.as_ref().expect("a comparison");
        assert!(compare.chooser.is_none());
        assert_eq!(compare.left, Version::Commit("0123456789abcdef".into()));
    }
}
