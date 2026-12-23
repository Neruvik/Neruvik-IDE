//! The diff and hunk windows, and moving changes from a diff into the working directory.

use super::{
    Action, App, Change, Context, HunkAction, Moved, Place, RichText, Source, diff_view, pal,
    stash, tools, workspace,
};

impl App {
    pub(crate) fn diff_window(&mut self, ctx: &Context) {
        let Some(window) = self.tool_window_with(tools::Tool::Diff, 0.0) else {
            return;
        };
        if self.git.diff.is_none() {
            return;
        }
        self.init_diff_look();
        self.git.view.look.layout = self.preferences.diff.layout;
        let caps = self.diff_caps();
        let mut events = Vec::new();
        window.show(ctx, |ui| {
            if let Some(diff) = &self.git.diff {
                events = self.git.view.show(ui, diff, caps);
            }
        });
        self.diff_events(events, ctx);
    }

    /// Take the look from the project when it keeps one, and from the preferences otherwise.
    fn init_diff_look(&mut self) {
        if self.git.view_ready {
            return;
        }
        self.git.view_ready = true;
        let project = self.workspace.as_ref().and_then(|w| w.settings.diff);
        self.git.view.look = project.unwrap_or(self.preferences.diff);
        self.git.view.keep = project.is_some();
    }

    /// Changed files in the order of the Changes list, for "File 3 / 8".
    fn diff_files(&self) -> Vec<(Change, Place)> {
        let Some(status) = &self.git.status else {
            return Vec::new();
        };
        let staged = status
            .staged
            .iter()
            .cloned()
            .map(|change| (change, Place::Staged));
        let work = status
            .changed()
            .into_iter()
            .chain(status.untracked())
            .map(|change| (change, Place::Work));
        staged.chain(work).collect()
    }

    /// What the open diff lets the person do with its hunks and its file.
    fn diff_caps(&self) -> diff_view::Caps {
        if let Some(diff) = self
            .git
            .diff
            .as_ref()
            .filter(|diff| diff.origin.is_none() && diff.sides.is_some())
        {
            return diff_view::Caps {
                file: self.compare_position(diff.path.as_deref()),
                move_changes: self.move_kind(),
                can_undo: !self.git.moves.is_empty(),
                ..diff_view::Caps::default()
            };
        }
        let Some((change, place, unsaved)) = self.git.diff.as_ref().and_then(|diff| {
            diff.origin
                .as_ref()
                .map(|(change, place)| (change.clone(), *place, diff.unsaved))
        }) else {
            return diff_view::Caps {
                move_changes: self.move_kind(),
                can_undo: !self.git.moves.is_empty(),
                ..diff_view::Caps::default()
            };
        };
        // A diff of unsaved text does not match the file on disk, so its hunks and file cannot be
        // staged or reverted; moving between files still works.
        let plain =
            !unsaved && change.original.is_none() && matches!(change.mark, 'M' | 'D' | 'T' | 'A');
        let tracked = plain && change.mark != 'A';
        let files = self.diff_files();
        let at = files
            .iter()
            .position(|(other, there)| other.path == change.path && *there == place);
        diff_view::Caps {
            move_changes: None,
            can_undo: false,
            stage_hunk: place == Place::Work && plain,
            unstage_hunk: place == Place::Staged && plain,
            revert_hunk: place == Place::Work && tracked,
            stage_file: match place {
                _ if unsaved => None,
                Place::Work => Some(false),
                Place::Staged => Some(true),
                Place::Head => None,
            },
            revert_file: place == Place::Work && tracked,
            file: at.map(|at| (at, files.len())),
        }
    }

    fn diff_events(&mut self, events: Vec<diff_view::Event>, ctx: &Context) {
        use diff_view::Event;
        for event in events {
            if let Event::Look { keep } = event {
                self.remember_look(keep);
                continue;
            }
            let Some((change, place)) = self.git.diff.as_ref().and_then(|diff| diff.origin.clone())
            else {
                match event {
                    Event::OpenFile => {
                        if let Some(path) =
                            self.git.diff.as_ref().and_then(|diff| diff.path.clone())
                        {
                            self.open_tab(&path);
                        }
                    }
                    Event::File(step) => self.compare_step(step, false, ctx),
                    Event::Neighbor(step) => self.compare_step(step, true, ctx),
                    Event::MoveHunk(_) | Event::MoveLines(_) | Event::MoveUndo => {
                        self.move_event(&event, ctx);
                    }
                    _ => {}
                }
                continue;
            };
            match event {
                Event::StageHunk(index) | Event::UnstageHunk(index) => {
                    let action = if matches!(event, Event::StageHunk(_)) {
                        HunkAction::Stage
                    } else {
                        HunkAction::Unstage
                    };
                    if let Some(patch) = self
                        .git
                        .diff
                        .as_ref()
                        .and_then(|diff| diff.hunk(index))
                        .map(crate::hunks::Hunk::patch)
                    {
                        self.git.reopen = Some((change, place));
                        self.run_git(Action::Hunk { patch, action }, ctx);
                    }
                }
                Event::RevertHunk(index) => {
                    self.git.confirm_hunk = self
                        .git
                        .diff
                        .as_ref()
                        .and_then(|diff| diff.hunk(index))
                        .map(|hunk| (hunk.patch(), change));
                }
                Event::StageFile => {
                    self.git.reopen = Some((change.clone(), place));
                    self.run_git(Action::StageMany(vec![change]), ctx);
                }
                Event::UnstageFile => {
                    self.git.reopen = Some((change.clone(), place));
                    self.run_git(Action::UnstageMany(vec![change]), ctx);
                }
                Event::RevertFile => self.git.confirm = Some(change),
                Event::OpenFile => self.open_tab(&change.path),
                Event::File(step) | Event::Neighbor(step) => {
                    let files = self.diff_files();
                    let at = files
                        .iter()
                        .position(|(other, there)| other.path == change.path && *there == place);
                    if let Some(next) = at
                        .and_then(|at| at.checked_add_signed(step))
                        .and_then(|next| files.get(next))
                    {
                        let (next, there) = next.clone();
                        if matches!(event, Event::Neighbor(_)) {
                            self.git.view.arrive = Some(step < 0);
                        }
                        self.open_diff(&next, there, ctx);
                    }
                }
                Event::Look { .. }
                | Event::MoveHunk(_)
                | Event::MoveLines(_)
                | Event::MoveSelected
                | Event::MoveUndo => {}
            }
        }
    }

    /// Where the open diff can move its changes: into the working directory, or from a stash.
    fn move_kind(&self) -> Option<diff_view::Move> {
        let diff = self.git.diff.as_ref().filter(|diff| !diff.unsaved)?;
        match diff.source.as_deref()? {
            Source::Compare { from, to, change } => {
                if change.original.is_some() || !matches!(change.mark, 'M' | 'A' | 'D' | 'T') {
                    return None;
                }
                match (from, to) {
                    (stash::Rev::Ref(_), stash::Rev::Work) => {
                        Some(diff_view::Move::ToWork { work_left: false })
                    }
                    (stash::Rev::Work, stash::Rev::Ref(_)) => {
                        Some(diff_view::Move::ToWork { work_left: true })
                    }
                    _ => None,
                }
            }
            Source::Stash { .. } => Some(diff_view::Move::Apply),
        }
    }

    /// Move a hunk or lines of the open diff into the working directory, or take the last move
    /// back.
    pub(super) fn move_event(&mut self, event: &diff_view::Event, ctx: &Context) {
        use diff_view::Event;
        if self.git.job.is_some() {
            self.git.queued_move.get_or_insert_with(|| event.clone());
            return;
        }
        let Some(kind) = self.move_kind() else { return };
        if matches!(*event, Event::MoveUndo) {
            if let Some(last) = self.git.moves.last() {
                let undo = last.undone();
                self.start_move(undo, true, ctx);
            }
            return;
        }
        let Some(diff) = &self.git.diff else { return };
        let Some(source) = diff.source.as_deref().cloned() else {
            return;
        };
        // A patch from the commit to the working directory goes into the working directory by
        // being taken back out of it.
        let reverse = matches!(kind, diff_view::Move::ToWork { work_left: false });
        let patch = match event {
            Event::MoveHunk(index) => diff.hunk(*index).map(crate::hunks::Hunk::patch),
            Event::MoveLines(lines) => {
                let mut picked: Vec<(&crate::hunks::Hunk, std::collections::HashSet<_>)> =
                    Vec::new();
                for (index, added, number) in lines {
                    let Some(hunk) = diff.hunk(*index) else {
                        continue;
                    };
                    match picked
                        .iter_mut()
                        .find(|(other, _)| std::ptr::eq(*other, hunk))
                    {
                        Some((_, chosen)) => {
                            chosen.insert((*added, *number));
                        }
                        None => picked.push((hunk, [(*added, *number)].into_iter().collect())),
                    }
                }
                crate::hunks::pick_patch(&picked, reverse)
            }
            _ => None,
        };
        let Some(patch) = patch else { return };
        let action = if reverse {
            HunkAction::Revert
        } else {
            HunkAction::Apply
        };
        self.start_move(
            Moved {
                patch,
                action,
                source,
            },
            false,
            ctx,
        );
    }

    fn start_move(&mut self, moved: Moved, undo: bool, ctx: &Context) {
        let path = match &moved.source {
            Source::Compare { change, .. } | Source::Stash { change, .. } => change.path.clone(),
        };
        if self
            .tabs
            .iter()
            .any(|tab| tab.relative == path && tab.dirty())
        {
            self.status = t!("diff.move_unsaved", path = path.display()).into_owned();
            return;
        }
        self.git.reload.push(path);
        self.git.moving = Some((moved.clone(), undo));
        self.run_git(
            Action::Move {
                patch: moved.patch,
                action: moved.action,
                undo,
            },
            ctx,
        );
    }

    /// A move or an undo went through: keep it for undoing, and show the diff again.
    pub(super) fn finish_move(&mut self, undone: bool, ctx: &Context) {
        let Some((moved, _)) = self.git.moving.take() else {
            return;
        };
        if undone {
            self.git.moves.pop();
            self.status = t!("diff.move_undone").into_owned();
        } else {
            self.status = t!("diff.moved").into_owned();
            self.git.moves.push(moved.undone().undone());
        }
        match moved.source {
            Source::Compare { change, .. } => self.open_compare_diff(change, ctx),
            Source::Stash { index, change } => self.open_stash_diff(index, change, ctx),
        }
    }

    /// Keep how the diff is drawn: in the project when it asks to, and otherwise as the default.
    fn remember_look(&mut self, keep: Option<bool>) {
        let look = self.git.view.look;
        // Inline or side by side is the same everywhere and for every project.
        if look.layout != self.preferences.diff.layout {
            self.preferences.diff.layout = look.layout;
            self.save_preferences();
        }
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        match keep {
            Some(true) => workspace.settings.diff = Some(look),
            Some(false) => {
                workspace.settings.diff = None;
                self.git.view.look = self.preferences.diff;
            }
            None if self.git.view.keep => workspace.settings.diff = Some(look),
            None => {
                self.preferences.diff = look;
                self.save_preferences();
                return;
            }
        }
        let path = workspace.root().join(".neruvik/config.json");
        if let Err(error) = workspace::write_json(&path, &workspace.settings) {
            self.status = format!("Git: {error}");
        }
    }

    pub(crate) fn hunk_window(&mut self, ctx: &Context) {
        let Some((_, change)) = self.git.confirm_hunk.clone() else {
            return;
        };
        let mut decision = None;
        egui::Window::new(t!("diff.revert_title"))
            .id(egui::Id::unique("revert_hunk"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("diff.revert_body", path = change.path.display()));
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new(t!("diff.revert_confirm")).color(pal().error))
                        .clicked()
                    {
                        decision = Some(true);
                    }
                    if ui.button(t!("common.cancel")).clicked() {
                        decision = Some(false);
                    }
                });
            });
        match decision {
            Some(true) => {
                if let Some((patch, change)) = self.git.confirm_hunk.take() {
                    self.git.reload.push(change.path.clone());
                    self.git.reopen = Some((change, Place::Work));
                    self.run_git(
                        Action::Hunk {
                            patch,
                            action: HunkAction::Revert,
                        },
                        ctx,
                    );
                }
            }
            Some(false) => self.git.confirm_hunk = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        RunUiQuiet,
        diff_view::{Event, Layout},
        git::texts_diff,
    };

    #[test]
    fn a_comparison_switches_between_inline_and_side_by_side() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.preferences_path = None;
        app.preferences.diff.layout = Layout::Inline;
        // Like the diff of two branches: it does not come from a change of the working tree.
        let diff = texts_diff(std::path::Path::new("a.txt"), "base", "one\n", "two\n");
        assert!(diff.origin.is_none());
        app.git.set_diff(diff);
        app.show_tool(tools::Tool::Diff);
        for layout in [Layout::Split, Layout::Inline] {
            app.git.view.look.layout = layout;
            app.diff_events(vec![Event::Look { keep: None }], &ctx);
            // The next frame draws what the preferences say.
            app.tool_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            ));
            ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                app.diff_window(&ui.ctx().clone());
            });
            assert_eq!(app.git.view.look.layout, layout);
        }
    }
}
