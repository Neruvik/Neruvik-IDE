use crate::{
    preferences::AutoSave, ui::editor::editor_id, App, Closing, Context, Duration, Instant,
};

const DELAY: Duration = Duration::from_secs(1);

/// Observe edits once per revision so a failed save does not retry each frame.
#[derive(Default)]
pub(super) struct State {
    observed: Option<(AutoSave, u64)>,
    deadline: Option<Instant>,
    focused: bool,
}

impl State {
    pub(super) fn attempted(&mut self, mode: AutoSave, revision: u64) {
        self.observed = Some((mode, revision));
        self.deadline = None;
    }

    pub(super) fn due(
        &mut self,
        ctx: &Context,
        mode: AutoSave,
        revision: u64,
        dirty: bool,
        focused: bool,
    ) -> bool {
        let lost_focus = std::mem::replace(&mut self.focused, focused) && !focused;
        let now = Instant::now();
        if self.observed != Some((mode, revision)) {
            self.observed = Some((mode, revision));
            self.deadline = (mode == AutoSave::AfterDelay && dirty).then_some(now + DELAY);
        }
        if !dirty {
            self.deadline = None;
            return false;
        }
        if let Some(deadline) = self.deadline {
            if deadline <= now {
                return true;
            }
            ctx.request_repaint_after(deadline - now);
        }
        mode == AutoSave::OnFocusLoss && lost_focus
    }
}

impl App {
    pub(super) fn auto_save_tabs(&mut self, ctx: &Context) {
        if self.closing != Closing::No {
            return;
        }
        let focused_tab = self.active.filter(|&index| {
            self.tool.is_none()
                && ctx.input(|input| input.focused)
                && ctx.memory(|memory| {
                    let root = self.workspace.as_ref().map(crate::Workspace::root);
                    memory.has_focus(editor_id(root, &self.tabs[index].relative))
                })
        });
        let mode = self.preferences.auto_save;
        for index in 0..self.tabs.len() {
            let tab = &mut self.tabs[index];
            let dirty = mode != AutoSave::Off && tab.dirty();
            if tab
                .auto_save
                .due(ctx, mode, tab.changes, dirty, focused_tab == Some(index))
            {
                self.save_automatically(index, ctx);
                ctx.request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AutoSave, Context, Instant, State};
    use crate::{preferences::Preferences, ui::editor::editor_id, App};
    use std::{fs, io, path::Path};

    #[test]
    fn legacy_preferences_have_autosave_off() -> serde_json::Result<()> {
        let preferences: Preferences = serde_json::from_str(r#"{"format_on_save":false}"#)?;
        assert_eq!(preferences.auto_save, AutoSave::Off);
        assert!(!preferences.format_on_save);
        Ok(())
    }

    #[test]
    fn delay_restarts_after_edits_and_an_attempt_consumes_it() {
        let ctx = Context::default();
        let mut state = State::default();
        let mode = AutoSave::AfterDelay;
        assert!(!state.due(&ctx, mode, 1, true, true));
        state.deadline = Some(Instant::now());
        assert!(!state.due(&ctx, mode, 2, true, true));
        state.deadline = Some(Instant::now());
        assert!(state.due(&ctx, mode, 2, true, true));
        state.attempted(mode, 2);
        assert!(!state.due(&ctx, mode, 2, true, false));
    }

    #[test]
    fn focus_loss_saves_previous_tab_but_preserves_external_changes() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        fs::write(root.join("a.txt"), "a")?;
        fs::write(root.join("b.txt"), "b")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(Path::new("a.txt"));
        app.preferences.auto_save = AutoSave::OnFocusLoss;
        ctx.input_mut(|input| input.focused = true);

        let editor = editor_id(Some(&root), Path::new("a.txt"));
        ctx.memory_mut(|memory| memory.request_focus(editor));
        app.tabs[0].text.push('1');
        app.tabs[0].changes += 1;
        app.auto_save_tabs(&ctx);
        assert_eq!(fs::read_to_string(root.join("a.txt"))?, "a");

        app.open_tab(Path::new("b.txt"));
        app.auto_save_tabs(&ctx);
        assert_eq!(fs::read_to_string(root.join("a.txt"))?, "a1");
        assert_eq!(app.active, Some(1));

        app.select(0);
        ctx.memory_mut(|memory| memory.request_focus(editor));
        app.tabs[0].text.push('2');
        app.tabs[0].changes += 1;
        app.auto_save_tabs(&ctx);
        fs::write(root.join("a.txt"), "external edit")?;
        ctx.input_mut(|input| input.focused = false);
        app.auto_save_tabs(&ctx);
        assert_eq!(fs::read_to_string(root.join("a.txt"))?, "external edit");
        assert_eq!(app.tabs[0].text, "a12");
        assert!(app.tabs[0].dirty());
        Ok(())
    }
}
