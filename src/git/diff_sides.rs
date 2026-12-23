//! The side-by-side view of the diff tab: whole files next to each other, the working copy in
//! an editor once its file is open, and buttons that revert or stage one change.

use super::{Action, App, Change, Context, Diff, Path, Place, Source, Ui, diff_view, stash};
use crate::compare::Side;
use crate::compare::sides::{Button, Shown, Sides, TAKE};
use crate::ui::editor::outline_match;
use neruvik_editor::gutter::{ActionId, ColorRole};

/// Stages a change, or takes it out of the index.
const INDEX: ActionId = ActionId("diff.index");

/// What the diff tab was last read again for: the open file's text and whether it was unsaved.
pub(super) type Followed = (String, bool);

impl Diff {
    /// The file whose working copy is on the right side, when the side-by-side view shows whole
    /// texts and the file is there to be edited.
    fn work_file(&self) -> Option<&Path> {
        self.texts.as_ref()?;
        let work = match (&self.origin, self.source.as_deref()) {
            (Some((change, place)), _) => *place != Place::Staged && change.mark != 'D',
            (None, Some(Source::Compare { to, .. })) => *to == stash::Rev::Work,
            _ => false,
        };
        self.path.as_deref().filter(|_| work)
    }

    /// Whether both sides have the file, so that a change of its lines can go from one to the
    /// other. A new or deleted file is staged and reverted as a whole.
    fn changes_lines(&self) -> bool {
        match (&self.origin, self.source.as_deref()) {
            (Some((change, _)), _) | (None, Some(Source::Compare { change, .. })) => {
                matches!(change.mark, 'M' | 'R' | 'C')
            }
            _ => false,
        }
    }

    /// Whether `other` shows the same two versions of the same file.
    fn shows_same(&self, other: &Self) -> bool {
        self.path == other.path && self.labels == other.labels && self.sides == other.sides
    }
}

impl App {
    /// Shows a diff in the diff tab: at the same place when it is the same file again.
    pub(super) fn line_up_diff(&mut self, diff: &Diff) {
        let old = self.git.diff.as_ref();
        let same = old.is_some_and(|old| old.shows_same(diff));
        let last = self.git.view.arrive == Some(true);
        let kept = self.git.view.sides.take().filter(|_| same);
        // An open file is ahead of what git read of it.
        let open = same && self.diff_document().is_some();
        self.git.view.sides = diff.texts.as_deref().map(|texts| match kept {
            Some(mut sides) => {
                sides.set_text(Side::Left, &texts[0]);
                if !open {
                    sides.set_text(Side::Right, &texts[1]);
                }
                sides
            }
            None => Sides::new(texts.clone(), last),
        });
    }

    /// The tab of the file whose working copy the diff tab shows on its right side.
    fn diff_document(&self) -> Option<usize> {
        let path = self.git.diff.as_ref()?.work_file()?;
        self.tabs.iter().position(|tab| tab.relative == path)
    }

    /// Whether the diff tab has the active document's editor in it.
    pub(crate) fn diff_edits(&self) -> bool {
        self.git.view.two_views() && self.diff_document().is_some()
    }

    /// Whether the file of the diff is open with changes that are not saved.
    pub(super) fn diff_unsaved(&self) -> bool {
        self.diff_document()
            .is_some_and(|index| self.tabs[index].dirty())
    }

    /// Reads the diff again when the open file is no longer what it was made from. While the
    /// file is edited side by side, the texts are compared as they are and git waits for a save.
    pub(super) fn follow_document(&mut self, ctx: &Context) {
        let (Some(index), Some(diff)) = (self.diff_document(), &self.git.diff) else {
            return;
        };
        let tab = &self.tabs[index];
        let dirty = tab.dirty();
        let same = diff
            .texts
            .as_ref()
            .is_some_and(|texts| texts[1] == tab.text && diff.unsaved == dirty);
        let waits = dirty && self.git.view.two_views();
        // Asked once for a text: a file that changed on disk would never match its tab.
        let asked = self
            .git
            .followed
            .as_ref()
            .is_some_and(|(text, unsaved)| *text == tab.text && *unsaved == dirty);
        if same || waits || asked || self.git.diff_job.is_some() || self.git.job.is_some() {
            return;
        }
        self.git.followed = Some((tab.text.clone(), dirty));
        if let Some((change, place)) = diff.origin.clone() {
            self.open_diff(&change, place, ctx);
        } else if let Some(Source::Compare { from, to, change }) = diff.source.as_deref().cloned()
            && let Some(sides) = diff.sides.clone()
        {
            let names = (sides, diff.title.clone());
            self.open_rev_diff(from, to, names, change, ctx);
        }
        self.git.diff_quiet = true;
    }

    /// The buttons beside the changes.
    fn diff_buttons(&self, diff: &Diff) -> Vec<Button> {
        let mut buttons = Vec::new();
        if !diff.changes_lines() {
            return buttons;
        }
        if diff.work_file().is_some() {
            let tooltip = if diff.origin.is_some() {
                t!("diff.revert_change")
            } else {
                t!("diff.move_change")
            };
            buttons.push(Button {
                action: TAKE,
                glyph: "\u{bb}",
                role: ColorRole::Accent,
                tooltip: tooltip.into_owned(),
                additions: true,
                enabled: true,
            });
        }
        let index = match diff.origin {
            Some((_, Place::Work)) => Some(("+", ColorRole::Success, t!("diff.stage_change"))),
            Some((_, Place::Staged)) => {
                Some(("\u{2212}", ColorRole::Warning, t!("diff.unstage_change")))
            }
            _ => None,
        };
        // What is staged is what the file has on disk.
        buttons.extend(index.map(|(glyph, role, tooltip)| Button {
            action: INDEX,
            glyph,
            role,
            tooltip: tooltip.into_owned(),
            additions: true,
            enabled: !diff.unsaved && !self.diff_unsaved(),
        }));
        buttons
    }

    /// The diff tab with two whole texts next to each other.
    pub(super) fn diff_sides_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let index = self.diff_document();
        let ready = index.map(|index| (index, self.prepare_compared(ctx, index)));
        let caps = diff_view::Caps {
            // The buttons work in the editor, which has an undo of its own.
            move_changes: None,
            can_undo: false,
            ..self.diff_caps()
        };
        let Some(diff) = &self.git.diff else {
            return;
        };
        let corner = ui.max_rect().center_top();
        let events = self.git.view.bars(ui, diff, caps);
        let buttons = self.diff_buttons(diff);
        let can_open = diff.work_file().is_some();
        let (Some(path), Some(mut sides)) = (diff.path.clone(), self.git.view.sides.take()) else {
            return;
        };
        let finds = self.find.open && self.tool_focused().is_some();
        if finds && ready.is_some() {
            self.find_bar(ui);
        }
        let look = self.git.view.look;
        sides.set_whitespace(look.whitespace);
        sides.show_blanks(look.show_chars);
        sides.set_collapse(!look.whole);
        if let Some(index) = index {
            sides.follow_text(&self.tabs[index].text);
        }
        let shown = Shown {
            path: &path,
            buttons: &buttons,
            ready: ready.as_ref(),
            can_open,
        };
        let done = self.show_sides(ui, &mut sides, shown);
        // What follows an edit looks at what the tab shows, so the texts are back by then.
        self.git.view.sides = Some(sides);
        if let Some((index, ready)) = &ready {
            if finds {
                outline_match(ui, &self.tabs[*index], &self.find.text);
            }
            if let Some(edit) = &done.edit {
                if edit.changed {
                    // The lines are to be aligned again.
                    ctx.request_repaint();
                }
                self.finish_editor(ctx, *index, ready, edit, corner);
            }
        }
        if let Some(at) = done.open_at
            && let Some(index) = self.open_work_copy(&path)
        {
            self.tabs[index].view.cursor = at;
            self.focus_editor = true;
        }
        if let Some((action, change)) = done.pressed {
            self.diff_button_pressed(action, change, &path, ctx);
        }
        self.diff_events(events, ctx);
    }

    fn diff_button_pressed(&mut self, action: ActionId, change: usize, path: &Path, ctx: &Context) {
        if action == INDEX {
            self.index_change(change, ctx);
        } else if let Some(index) = self.open_work_copy(path)
            && let Some(sides) = self.git.view.sides.take()
        {
            self.take_change(&sides, index, change, ctx);
            self.git.view.sides = Some(sides);
        }
    }

    /// The tab of a file, opened behind the diff when there is none yet.
    fn open_work_copy(&mut self, path: &Path) -> Option<usize> {
        let find = |app: &Self| app.tabs.iter().position(|tab| tab.relative == path);
        find(self).or_else(|| {
            self.open_behind(path);
            find(self)
        })
    }

    /// Stages a change of the working copy, or puts a staged one back to what HEAD has.
    fn index_change(&mut self, change: usize, ctx: &Context) {
        let origin = self.git.diff.as_ref().and_then(|diff| diff.origin.as_ref());
        let (Some((file, place)), Some(sides)) = (origin, &self.git.view.sides) else {
            return;
        };
        let Some((block, _)) = sides.change(change) else {
            return;
        };
        if self.git.job.is_some() {
            return;
        }
        let (index, lines, other, with) = match place {
            Place::Work => (Side::Left, &block.left, Side::Right, &block.right),
            Place::Staged => (Side::Right, &block.right, Side::Left, &block.left),
            Place::Head => return,
        };
        let edit = super::IndexEdit {
            expected: sides.text(index).to_owned(),
            lines: lines.clone(),
            with: sides
                .text(other)
                .split('\n')
                .skip(with.start)
                .take(with.len())
                .map(str::to_owned)
                .collect(),
        };
        let (file, place): (Change, Place) = (file.clone(), *place);
        self.git.reopen = Some((file.clone(), place));
        self.run_git(
            Action::Index {
                path: file.path,
                edit,
            },
            ctx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff_view::{Layout, Look};
    use crate::git::tests::{change, git_in, git_output, init_repo};
    use crate::{RunUiQuiet, tools};
    use egui::{Event as Input, Key, Modifiers, Pos2, Rect, vec2};
    use std::{fs, io, time::Duration};

    const FILE: &str = "notes.txt";

    /// The app with the side-by-side diff of a file that has changes, driven frame by frame.
    struct Harness {
        ctx: Context,
        app: App,
        time: f64,
        project: tempfile::TempDir,
    }

    impl Harness {
        fn new(head: &str, work: &str) -> io::Result<Self> {
            let project = tempfile::tempdir()?;
            let root = project.path();
            init_repo(root, &[]);
            fs::write(root.join(".gitignore"), ".neruvik/\n")?;
            fs::write(root.join(FILE), head)?;
            git_in(root, &["add", "-A"]);
            git_in(root, &["commit", "-q", "-m", "first"]);
            fs::write(root.join(FILE), work)?;
            let ctx = Context::default();
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.preferences_path = None;
            app.preferences.diff = Look {
                layout: Layout::Split,
                ..Look::default()
            };
            app.open_project(root, &ctx);
            let mut harness = Self {
                ctx,
                app,
                time: 0.0,
                project,
            };
            harness.open(Place::Work);
            Ok(harness)
        }

        fn open(&mut self, place: Place) {
            self.app.open_diff(&change(FILE, 'M'), place, &self.ctx);
            self.settle();
        }

        fn frame(&mut self, events: Vec<Input>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
                time: Some(self.time),
                events,
                ..egui::RawInput::default()
            };
            let app = &mut self.app;
            self.ctx.run_ui_quiet(input, |ui| {
                let ctx = ui.ctx().clone();
                app.shortcuts(&ctx);
                app.workbench(ui);
                app.poll_git(&ctx);
            });
        }

        /// Draws until git has answered and nothing is left to be read again.
        fn settle(&mut self) {
            let mut quiet = 0;
            for _ in 0..2000 {
                self.frame(vec![]);
                let git = &self.app.git;
                if git.job.is_some() || git.diff_job.is_some() || git.reopen.is_some() {
                    quiet = 0;
                    std::thread::sleep(Duration::from_millis(5));
                } else {
                    quiet += 1;
                }
                if quiet > 4 {
                    return;
                }
            }
            panic!("git did not answer");
        }

        fn press(&mut self, action: ActionId, change: usize) {
            let ctx = self.ctx.clone();
            self.app
                .diff_button_pressed(action, change, Path::new(FILE), &ctx);
            self.settle();
        }

        fn diff(&self) -> &Diff {
            self.app.git.diff.as_ref().expect("a diff is open")
        }

        fn buttons(&self) -> Vec<(ActionId, bool)> {
            let buttons = self.app.diff_buttons(self.diff());
            buttons.iter().map(|b| (b.action, b.enabled)).collect()
        }

        fn staged(&self) -> String {
            git_output(self.project.path(), &["show", ":notes.txt"])
        }

        fn on_disk(&self) -> io::Result<String> {
            fs::read_to_string(self.project.path().join(FILE))
        }

        fn text(&self) -> &str {
            &self.app.tabs[0].text
        }
    }

    #[test]
    fn a_change_is_staged_and_unstaged_alone() -> io::Result<()> {
        let mut harness = Harness::new("a\nb\nc\n", "A\nb\nc\nd\n")?;
        assert_eq!(harness.app.git.view.change_count(), 2);
        assert_eq!(harness.app.tabs.len(), 0, "looking at a diff opens no file");
        harness.press(INDEX, 1);
        assert_eq!(harness.staged(), "a\nb\nc\nd\n");
        assert_eq!(harness.app.git.view.change_count(), 1, "one is left");
        assert_eq!(harness.on_disk()?, "A\nb\nc\nd\n");
        harness.open(Place::Staged);
        assert_eq!(harness.buttons(), [(INDEX, true)]);
        harness.press(INDEX, 0);
        assert_eq!(harness.staged(), "a\nb\nc\n");
        Ok(())
    }

    #[test]
    fn a_change_is_reverted_in_the_editor_and_can_be_undone() -> io::Result<()> {
        let mut harness = Harness::new("a\nb\nc\n", "a\nb\nnew\nc\nd\n")?;
        harness.press(TAKE, 0);
        assert_eq!(harness.text(), "a\nb\nc\nd\n");
        assert_eq!(harness.app.tool, Some(tools::Tool::Diff), "the diff stays");
        assert_eq!(harness.on_disk()?, "a\nb\nnew\nc\nd\n", "not saved yet");
        assert_eq!(harness.app.git.view.change_count(), 1);
        assert_eq!(harness.buttons(), [(TAKE, true), (INDEX, false)]);
        for pressed in [true, false] {
            harness.frame(vec![Input::Key {
                key: Key::Z,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }]);
        }
        harness.settle();
        assert_eq!(harness.text(), "a\nb\nnew\nc\nd\n");
        Ok(())
    }

    #[test]
    fn a_save_lets_the_change_be_staged_again() -> io::Result<()> {
        let mut harness = Harness::new("a\nb\n", "A\nb\n")?;
        let index = harness.app.open_work_copy(Path::new(FILE));
        assert_eq!(index, Some(0));
        harness.app.focus_editor = true;
        harness.settle();
        assert!(harness.app.editor_shown());
        harness.frame(vec![Input::Text("X".into())]);
        harness.settle();
        assert_eq!(harness.text(), "XA\nb\n");
        assert_eq!(harness.buttons(), [(TAKE, true), (INDEX, false)]);
        harness.app.save(&harness.ctx.clone());
        harness.settle();
        assert_eq!(harness.buttons(), [(TAKE, true), (INDEX, true)]);
        assert_eq!(harness.diff().texts.as_ref().unwrap()[1], "XA\nb\n");
        harness.press(INDEX, 0);
        assert_eq!(harness.staged(), "XA\nb\n");
        Ok(())
    }

    #[test]
    fn the_hunks_follow_what_was_typed_side_by_side() -> io::Result<()> {
        let mut harness = Harness::new("a\nb\n", "A\nb\n")?;
        harness.press(TAKE, 0);
        assert_eq!(harness.text(), "a\nb\n");
        harness.app.preferences.diff.layout = Layout::Inline;
        harness.settle();
        assert_eq!(harness.diff().added, 0, "nothing differs any more");
        assert!(!harness.app.editor_shown());
        Ok(())
    }

    #[test]
    fn the_file_is_edited_beside_its_diff() -> io::Result<()> {
        let mut harness = Harness::new("a\nb\n", "A\nb\n")?;
        harness.app.open_tab(Path::new(FILE));
        harness.settle();
        harness.app.show_tool(tools::Tool::Diff);
        harness.app.split_pane(crate::panes::Direction::Right);
        harness.settle();
        assert_eq!(harness.app.panes.all().len(), 2);
        assert_eq!(harness.app.tool_focused(), Some(tools::Tool::Diff));
        harness.app.step_pane(true);
        harness.settle();
        assert_eq!(harness.app.tool_focused(), None);
        harness.app.tabs[0].jump_to(0);
        harness.settle();
        harness.frame(vec![Input::Text("X".into())]);
        harness.settle();
        assert_eq!(harness.text(), "XA\nb\n", "typed once, in the tab");
        assert_eq!(harness.app.tool_focused(), None, "the focus stays there");
        assert_eq!(harness.app.git.view.change_count(), 1);
        harness.app.save(&harness.ctx.clone());
        harness.settle();
        assert_eq!(harness.diff().texts.as_ref().unwrap()[1], "XA\nb\n");
        assert_eq!(harness.app.tool_focused(), None);
        harness.app.step_pane(true);
        harness.settle();
        assert!(harness.app.editor_shown());
        harness.frame(vec![Input::Text("Y".into())]);
        harness.settle();
        assert_eq!(harness.text().matches('Y').count(), 1, "typed in the diff");
        assert_eq!(harness.app.tool_focused(), Some(tools::Tool::Diff));
        Ok(())
    }

    #[test]
    fn the_diff_read_again_leaves_another_tool_in_front() -> io::Result<()> {
        let mut harness = Harness::new("a\nb\n", "A\nb\n")?;
        harness.press(TAKE, 0);
        harness.app.save(&harness.ctx.clone());
        harness.frame(vec![]);
        harness.app.tool = None;
        harness.settle();
        assert_eq!(harness.app.tool, None);
        Ok(())
    }

    #[test]
    fn whole_files_are_not_split_into_changes() -> io::Result<()> {
        let mut harness = Harness::new("a\n", "a\n")?;
        fs::write(harness.project.path().join("new.txt"), "x\n")?;
        let ctx = harness.ctx.clone();
        let new = change("new.txt", '?');
        harness.app.open_diff(&new, Place::Work, &ctx);
        harness.settle();
        assert!(harness.app.git.view.two_views());
        assert_eq!(harness.buttons(), []);
        fs::write(harness.project.path().join(FILE), b"\xff\xfe")?;
        harness.open(Place::Work);
        assert!(!harness.app.git.view.two_views(), "not text");
        Ok(())
    }
}
