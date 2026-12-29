//! The Git panel while a merge, rebase or cherry-pick is stopped on conflicts: the banner with
//! Continue, Skip and Abort, the conflicted files, the ones settled, and the progress.

use super::{
    Action, App, Change, Color32, Context, FontId, Place, Status, Stroke, Ui, clipped, mark_color,
    name, paint_chevron, paint_text, pal,
};
use crate::button::ActionButton;
use crate::dialog::{Answer, Confirm};
use crate::git::operation::{Conflict, Conflicted, Kind, Operation, Step};
use crate::message::Message;
use egui::{Align2, Rect, Sense, pos2, vec2};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// A file row is two lines tall: the name and the folder.
const ROW: f32 = 38.0;
const HEADER: f32 = 26.0;
/// Room under the lists for the progress.
const FOOTER: f32 = 64.0;

/// What a click in the lists asked for.
enum Pick {
    Conflict(PathBuf),
    Diff(Change),
    Fold(String),
}

/// How the conflicts of a file are counted for the progress.
struct Progress {
    done: usize,
    total: usize,
    files: usize,
}

impl App {
    /// The panel's whole content while conflicts or an operation are pending.
    pub(super) fn conflicts_panel(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        status: &Status,
        busy: bool,
    ) -> Option<Action> {
        let mut action = None;
        if let Some(operation) = &status.operation {
            action = self.operation_message(ui, status, operation, busy);
        }
        let height = (ui.available_height() - FOOTER).max(60.0);
        let mut pick = None;
        egui::ScrollArea::vertical()
            .id_salt("git-conflicts")
            .auto_shrink([false, false])
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| pick = self.conflict_lists(ui, status));
        match pick {
            Some(Pick::Conflict(path)) => self.open_conflict(&path),
            Some(Pick::Diff(change)) => self.open_diff(&change, Place::Staged, ctx),
            Some(Pick::Fold(key)) if !self.git.collapsed.remove(&key) => {
                self.git.collapsed.insert(key);
            }
            Some(Pick::Fold(_)) | None => {}
        }
        self.conflict_progress(ui, status);
        action
    }

    fn operation_message(
        &mut self,
        ui: &mut Ui,
        status: &Status,
        operation: &Operation,
        busy: bool,
    ) -> Option<Action> {
        let (title, text) = operation_texts(status, operation);
        let text = match operation.step {
            Some((at, total)) => {
                let step = t!("git.operation.step", at = at, total = total);
                format!("{step}\n{text}")
            }
            None => text,
        };
        let can_continue = status.conflicts.is_empty() && !busy;
        let buttons = |ui: &mut Ui| operation_buttons(ui, operation.kind, can_continue, !busy);
        let (pressed, _) = Message::warning(text).title(title).show_with(ui, buttons);
        ui.add_space(8.0);
        let step = pressed?;
        if step == Step::Abort {
            self.git.confirm_abort = true;
            None
        } else {
            Some(Action::Operation(operation.kind, step))
        }
    }

    /// The question before an operation is aborted.
    pub(super) fn abort_window(&mut self, ctx: &Context) -> Option<Action> {
        if !self.git.confirm_abort {
            return None;
        }
        let kind = self.git.status.as_ref()?.operation.as_ref()?.kind;
        let answer = Confirm::new(
            "git-abort-operation",
            t!("git.operation.abort.title"),
            t!("git.operation.abort.confirm"),
        )
        .danger()
        .show(ctx, |ui| {
            ui.label(t!("git.operation.abort.body"));
        })?;
        self.git.confirm_abort = false;
        (answer == Answer::Confirm).then_some(Action::Operation(kind, Step::Abort))
    }

    fn conflict_lists(&self, ui: &mut Ui, status: &Status) -> Option<Pick> {
        let mut pick = None;
        let open = self.conflict.as_ref().map(|view| view.path.clone());
        let live = self
            .conflict
            .as_ref()
            .map(|view| (view.path.clone(), view.progress()));
        let settled = &self.git.settled;
        if !status.conflicts.is_empty() {
            let folded = self.git.collapsed.contains("conflicts:open");
            if header(
                ui,
                &t!("git.conflicts.section.conflicts"),
                status.conflicts.len(),
                folded,
                pal().error.gamma_multiply(0.3),
            ) {
                pick = Some(Pick::Fold("conflicts:open".into()));
            }
            if !folded {
                for conflict in &status.conflicts {
                    let (text, tone) = unresolved_text(conflict, live.as_ref());
                    let selected = open.as_deref() == Some(conflict.path.as_path());
                    if file_row(ui, 'U', &conflict.path, &text, tone, selected) {
                        pick = Some(Pick::Conflict(conflict.path.clone()));
                    }
                }
            }
        }
        if !settled.is_empty() {
            let folded = self.git.collapsed.contains("conflicts:resolved");
            if header(
                ui,
                &t!("git.conflicts.section.resolved"),
                settled.len(),
                folded,
                pal().green.gamma_multiply(0.3),
            ) {
                pick = Some(Pick::Fold("conflicts:resolved".into()));
            }
            if !folded {
                for (path, _) in settled {
                    let change = status
                        .staged
                        .iter()
                        .find(|change| change.path == *path)
                        .cloned()
                        .unwrap_or_else(|| Change {
                            path: path.clone(),
                            original: None,
                            mark: 'M',
                        });
                    if file_row(
                        ui,
                        change.mark,
                        path,
                        &t!("git.conflicts.resolved"),
                        pal().green,
                        false,
                    ) {
                        pick = Some(Pick::Diff(change));
                    }
                }
            }
        }
        let rest: Vec<&Change> = status
            .staged
            .iter()
            .filter(|change| !settled.iter().any(|(path, _)| *path == change.path))
            .collect();
        if !rest.is_empty()
            && let Some(operation) = &status.operation
        {
            let folded = self.git.collapsed.contains("conflicts:staged");
            let title = match operation.kind {
                Kind::Rebase => t!("git.conflicts.section.rebase"),
                Kind::Merge => t!("git.conflicts.section.merge"),
                Kind::CherryPick => t!("git.conflicts.section.cherry_pick"),
                Kind::Revert => t!("git.conflicts.section.revert"),
            };
            if header(ui, &title, rest.len(), folded, pal().soft_line) {
                pick = Some(Pick::Fold("conflicts:staged".into()));
            }
            if !folded {
                for change in rest {
                    if file_row(
                        ui,
                        change.mark,
                        &change.path,
                        &t!("git.conflicts.staged"),
                        pal().muted,
                        false,
                    ) {
                        pick = Some(Pick::Diff(change.clone()));
                    }
                }
            }
        }
        pick
    }

    /// "Resolved 4 of 7 conflicts in 3 files." with a bar.
    fn conflict_progress(&self, ui: &mut Ui, status: &Status) {
        let progress = self.progress_of(status);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOTER), Sense::hover());
        ui.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0_f32, pal().line),
        );
        let text = t!(
            "git.conflicts.progress",
            done = progress.done,
            total = crate::i18n::plural("git.conflicts.total", progress.total),
            files = crate::i18n::plural("git.conflicts.files", progress.files)
        );
        ui.painter().text(
            pos2(rect.left() + 14.0, rect.top() + 24.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(12.0),
            pal().muted,
        );
        let track = Rect::from_min_size(
            pos2(rect.left() + 14.0, rect.top() + 40.0),
            vec2(rect.width() - 28.0, 6.0),
        );
        ui.painter().rect_filled(track, 3, pal().soft_line);
        if progress.total > 0 {
            let share = progress.done as f32 / progress.total as f32;
            let fill = Rect::from_min_size(track.min, vec2(track.width() * share, track.height()));
            ui.painter()
                .rect_filled(fill, 3, pal().green.gamma_multiply(0.85));
        }
    }

    fn progress_of(&self, status: &Status) -> Progress {
        let settled: usize = self.git.settled.iter().map(|(_, count)| count).sum();
        let mut total = settled;
        let mut done = settled;
        for conflict in &status.conflicts {
            total += conflict.count;
            if let Some(view) = &self.conflict
                && view.path == conflict.path
            {
                done += view.progress().0.min(conflict.count);
            }
        }
        Progress {
            done,
            total,
            files: self.git.settled.len() + status.conflicts.len(),
        }
    }
}

/// What a conflicted file's row says on the right.
fn unresolved_text(
    conflict: &Conflicted,
    live: Option<&(PathBuf, (usize, usize))>,
) -> (String, Color32) {
    let red = |text: Cow<'static, str>| (text.into_owned(), pal().error);
    match conflict.kind {
        Conflict::DeletedByUs => red(t!("git.conflicts.deleted_by_us")),
        Conflict::DeletedByThem => red(t!("git.conflicts.deleted_by_them")),
        Conflict::AddedByUs => red(t!("git.conflicts.added_by_us")),
        Conflict::AddedByThem => red(t!("git.conflicts.added_by_them")),
        Conflict::BothDeleted => red(t!("git.conflicts.both_deleted")),
        Conflict::BothAdded | Conflict::BothModified => {
            let done = live
                .filter(|(path, _)| *path == conflict.path)
                .map_or(0, |(_, (done, _))| *done);
            let left = conflict.count.saturating_sub(done);
            if left == 0 {
                (t!("git.conflicts.resolved").into_owned(), pal().green)
            } else if done > 0 {
                red(t!("git.conflicts.partly", n = left, total = conflict.count))
            } else {
                red(t!("git.conflicts.unresolved", n = left))
            }
        }
    }
}

/// The banner's title and what it says about the step that stopped.
fn operation_texts(status: &Status, operation: &Operation) -> (String, String) {
    let base = match operation.kind {
        Kind::Rebase => t!("git.operation.title.rebase"),
        Kind::Merge => t!("git.operation.title.merge"),
        Kind::CherryPick => t!("git.operation.title.cherry_pick"),
        Kind::Revert => t!("git.operation.title.revert"),
    };
    let title = base.into_owned();
    let text = if status.conflicts.is_empty() {
        t!("git.operation.ready")
    } else {
        match operation.kind {
            Kind::Merge => t!(
                "git.operation.merging",
                incoming = operation.incoming,
                local = operation.local
            ),
            Kind::Rebase => t!(
                "git.operation.applying",
                hash = operation.incoming_hash,
                subject = operation.subject,
                onto = operation.local
            ),
            Kind::CherryPick | Kind::Revert => t!(
                "git.operation.applying_plain",
                hash = operation.incoming_hash,
                subject = operation.subject
            ),
        }
    };
    (title, text.into_owned())
}

/// What to do with the operation that stopped, in as many rows as they need.
fn operation_buttons(ui: &mut Ui, kind: Kind, can_continue: bool, enabled: bool) -> Option<Step> {
    let mut buttons = vec![(
        ActionButton::primary(t!("git.operation.continue")).enabled(can_continue),
        Step::Continue,
    )];
    if kind.can_skip() {
        let skip = ActionButton::secondary(t!("git.operation.skip")).enabled(enabled);
        buttons.push((skip, Step::Skip));
    }
    let abort = ActionButton::secondary(t!("git.operation.abort")).enabled(enabled);
    buttons.push((abort, Step::Abort));
    ui.add_space(4.0);
    let mut pressed = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(6.0);
        for (button, step) in buttons {
            if ui.add(button.toolbar()).clicked() {
                pressed = Some(step);
            }
        }
    });
    pressed
}

/// A section's title with its count. Gives whether it was clicked, to fold it.
fn header(ui: &mut Ui, title: &str, count: usize, folded: bool, badge: Color32) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, !folded, title));
    let y = rect.center().y;
    paint_chevron(ui, pos2(rect.left() + 14.0, y), !folded, pal().muted);
    let galley = clipped(
        ui,
        title,
        FontId::proportional(11.5),
        pal().ink,
        rect.width(),
    );
    let after = paint_text(ui, galley, rect.left() + 28.0, y);
    let number = clipped(
        ui,
        &count.to_string(),
        FontId::proportional(10.5),
        pal().ink,
        30.0,
    );
    let pill = Rect::from_min_size(
        pos2(after + 8.0, y - 8.0),
        vec2(number.size().x + 12.0, 16.0),
    );
    ui.painter().rect_filled(pill, 8, badge);
    paint_text(ui, number, pill.left() + 6.0, y);
    response.clicked()
}

/// A file with its folder under the name, a badge, and a note on the right.
fn file_row(
    ui: &mut Ui,
    mark: char,
    path: &Path,
    note: &str,
    tone: Color32,
    selected: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let file = name(path);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &file));
    if selected {
        ui.painter().rect_filled(rect, 0.0, pal().active);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().card);
    }
    let center = pos2(rect.left() + 22.0, rect.center().y);
    let badge = Rect::from_center_size(center, vec2(17.0, 17.0));
    let color = if mark == 'U' {
        pal().error
    } else {
        mark_color(mark)
    };
    ui.painter().rect(
        badge,
        4,
        color.gamma_multiply(0.18),
        Stroke::new(1.0_f32, color.gamma_multiply(0.7)),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        mark,
        FontId::monospace(10.5),
        color,
    );
    let note_galley = clipped(
        ui,
        note,
        FontId::proportional(11.5),
        tone,
        rect.width() * 0.5,
    );
    let note_width = note_galley.size().x;
    paint_text(
        ui,
        note_galley,
        rect.right() - 12.0 - note_width,
        rect.center().y,
    );
    let room = rect.width() - 44.0 - note_width - 24.0;
    let ink = if selected {
        pal().active_ink
    } else {
        pal().ink
    };
    let galley = clipped(ui, &file, FontId::proportional(13.0), ink, room);
    let folder = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| parent.display().to_string());
    let name_top = if folder.is_some() {
        rect.top() + 5.0
    } else {
        rect.center().y - galley.size().y / 2.0
    };
    ui.painter()
        .galley(pos2(rect.left() + 40.0, name_top), galley, ink);
    if let Some(folder) = folder {
        let galley = clipped(ui, &folder, FontId::proportional(11.5), pal().muted, room);
        ui.painter().galley(
            pos2(rect.left() + 40.0, rect.top() + 21.0),
            galley,
            pal().muted,
        );
    }
    response.on_hover_text(path.display().to_string()).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    #[test]
    fn buttons_of_a_stopped_operation_stay_whole_and_inside_a_narrow_panel() {
        for room in [160.0_f32, 200.0, 400.0] {
            let page = |ui: &mut Ui| {
                ui.set_width(room);
                operation_buttons(ui, Kind::Rebase, true, true);
            };
            let mut harness = Harness::builder()
                .with_size(vec2(room + 16.0, 200.0))
                .build_ui(page);
            harness.run();
            let buttons = harness.get_all_by_role(egui::accesskit::Role::Button);
            let places: Vec<Rect> = buttons.map(|button| button.rect()).collect();
            assert_eq!(places.len(), 3);
            for place in &places {
                assert!(
                    place.width() >= 40.0 && place.right() <= room + 8.0,
                    "{places:?}"
                );
            }
            for pair in places.windows(2) {
                assert!(!pair[0].intersects(pair[1]), "{places:?}");
            }
        }
    }
}
