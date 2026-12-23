//! The Git panel while a merge, rebase or cherry-pick is stopped on conflicts: the banner with
//! Continue, Skip and Abort, the conflicted files, the ones settled, and the progress.

use super::{
    Action, App, Change, Color32, Context, FontId, Place, Status, Stroke, Ui, clipped, mark_color,
    name, paint_chevron, paint_text, pal,
};
use crate::git::operation::{Conflict, Conflicted, Kind, Operation, Step};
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
            action = self.operation_banner(ui, status, operation, busy);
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

    fn operation_banner(
        &mut self,
        ui: &mut Ui,
        status: &Status,
        operation: &Operation,
        busy: bool,
    ) -> Option<Action> {
        let width = ui.available_width();
        let (title, text) = banner_texts(status, operation);
        let progress = operation
            .step
            .map(|(at, total)| t!("git.operation.step", at = at, total = total).into_owned());
        let heading = clipped(
            ui,
            &title,
            FontId::proportional(13.0),
            pal().ink,
            width - 48.0,
        );
        let body = ui
            .painter()
            .layout(text, FontId::proportional(12.0), pal().muted, width - 28.0);
        let progress = progress.map(|text| {
            ui.painter()
                .layout_no_wrap(text, FontId::proportional(12.0), pal().amber)
        });
        let progress_height = progress
            .as_ref()
            .map_or(0.0, |galley| galley.size().y + 2.0);
        let height =
            14.0 + heading.size().y + 4.0 + progress_height + body.size().y + 10.0 + 28.0 + 14.0;
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter()
            .rect_filled(rect, 0.0, pal().amber.gamma_multiply(0.14));
        let heading_height = heading.size().y;
        branch_icon(
            ui,
            pos2(rect.left() + 20.0, rect.top() + 14.0 + heading_height / 2.0),
            pal().amber,
        );
        let mut y = rect.top() + 14.0;
        ui.painter()
            .galley(pos2(rect.left() + 34.0, y), heading, pal().ink);
        y += heading_height + 4.0;
        if let Some(progress) = progress {
            let step_height = progress.size().y + 2.0;
            ui.painter()
                .galley(pos2(rect.left() + 34.0, y - 2.0), progress, pal().amber);
            y += step_height;
        }
        let body_height = body.size().y;
        ui.painter()
            .galley(pos2(rect.left() + 14.0, y), body, pal().muted);
        y += body_height + 10.0;
        let step = operation_buttons(
            ui,
            pos2(rect.left() + 14.0, y),
            operation.kind,
            status.conflicts.is_empty() && !busy,
            !busy,
        )?;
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
        let mut decision = None;
        egui::Window::new(t!("git.operation.abort.title"))
            .id(egui::Id::unique("git-abort-operation"))
            .collapsible(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("git.operation.abort.body"));
                ui.horizontal(|ui| {
                    if ui.button(t!("common.cancel")).clicked() {
                        decision = Some(false);
                    }
                    if ui
                        .button(
                            egui::RichText::new(t!("git.operation.abort.confirm"))
                                .color(pal().error),
                        )
                        .clicked()
                    {
                        decision = Some(true);
                    }
                });
            });
        match decision {
            Some(true) => {
                self.git.confirm_abort = false;
                Some(Action::Operation(kind, Step::Abort))
            }
            Some(false) => {
                self.git.confirm_abort = false;
                None
            }
            None => None,
        }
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

fn branch_icon(ui: &Ui, at: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.3_f32, color);
    for center in [at + vec2(-4.0, -4.5), at + vec2(-4.0, 5.5)] {
        ui.painter().circle_stroke(center, 2.2, stroke);
    }
    ui.painter().circle_stroke(at + vec2(5.0, 5.5), 2.2, stroke);
    ui.painter()
        .line_segment([at + vec2(-4.0, -2.3), at + vec2(-4.0, 3.3)], stroke);
    ui.painter().add(egui::Shape::line(
        vec![
            at + vec2(-1.0, -4.5),
            at + vec2(3.0, -4.5),
            at + vec2(5.0, -2.5),
            at + vec2(5.0, 3.3),
        ],
        stroke,
    ));
}

/// The banner's title and what it says about the step that stopped.
fn banner_texts(status: &Status, operation: &Operation) -> (String, String) {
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

/// Continue, Skip and Abort from `at`. Gives the one pressed.
fn operation_buttons(
    ui: &mut Ui,
    at: egui::Pos2,
    kind: Kind,
    can_continue: bool,
    enabled: bool,
) -> Option<Step> {
    let mut pressed = None;
    let mut x = at.x;
    let room = ui.max_rect().right() - 14.0 - at.x;
    let buttons = [
        (
            t!("git.operation.continue"),
            Some(Step::Continue),
            can_continue,
            true,
        ),
        (
            t!("git.operation.skip"),
            kind.can_skip().then_some(Step::Skip),
            enabled,
            false,
        ),
        (t!("git.operation.abort"), Some(Step::Abort), enabled, false),
    ];
    let shown: Vec<_> = buttons
        .into_iter()
        .filter_map(|(label, step, enabled, primary)| Some((label, step?, enabled, primary)))
        .collect();
    let widths: Vec<f32> = shown
        .iter()
        .map(|(label, ..)| {
            ui.painter()
                .layout_no_wrap(label.to_string(), FontId::proportional(12.5), pal().ink)
                .size()
                .x
        })
        .collect();
    // Narrow panels squeeze the padding so that all the buttons stay inside.
    let gaps = 6.0 * (shown.len() as f32 - 1.0);
    let padding =
        ((room - gaps - widths.iter().sum::<f32>()) / shown.len() as f32).clamp(10.0, 24.0);
    for ((label, step, enabled, primary), text_width) in shown.into_iter().zip(widths) {
        let button = Rect::from_min_size(pos2(x, at.y), vec2(text_width + padding, 28.0));
        x = button.right() + 6.0;
        let response = ui.interact(
            button,
            ui.make_persistent_id(("git-operation", label.to_string())),
            Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, enabled, label.to_string())
        });
        let (fill, ink, border) = if primary && enabled {
            (pal().accent, pal().on_accent, pal().accent)
        } else if primary {
            (pal().active, pal().muted, pal().active)
        } else if response.hovered() && enabled {
            (pal().hover, pal().ink, pal().line)
        } else {
            (pal().card, pal().ink, pal().line)
        };
        ui.painter().rect(
            button,
            6,
            fill,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            button.center(),
            Align2::CENTER_CENTER,
            &label,
            FontId::proportional(12.5),
            ink,
        );
        if response.clicked() && enabled {
            pressed = Some(step);
        }
    }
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
