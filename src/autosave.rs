use crate::{App, Closing, Context, Duration, Instant, preferences::AutoSave, ui::editor::view_id};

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
            self.editor_shown()
                && ctx.input(|input| input.focused)
                && ctx.memory(|memory| {
                    let root = self.workspace.as_ref().map(crate::Workspace::root);
                    memory.has_focus(view_id(root, &self.tabs[index]))
                })
        });
        let mode = self.preferences.auto_save;
        for index in 0..self.tabs.len() {
            let tab = &mut self.tabs[index];
            let edited_during_write = tab
                .pending_write
                .as_ref()
                .is_some_and(|write| write.changes != tab.changes);
            let dirty = tab.dirty() || edited_during_write;
            if !dirty && !tab.saving() {
                tab.server_edit_requires_save = false;
            }
            let eligible = mode != AutoSave::Off
                && !tab.server_edit_requires_save
                && tab.outside.is_none()
                && dirty;
            if tab
                .auto_save
                .due(ctx, mode, tab.changes, eligible, focused_tab == Some(index))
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
    use crate::RunUiQuiet as _;
    use crate::{App, preferences::Preferences, ui::editor::editor_id};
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
    fn line_edit_and_tab_switch_in_one_frame_autosaves_the_edited_tab() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let first = root.join("a.txt");
        fs::write(&first, "a\n")?;
        fs::write(root.join("b.txt"), "b\n")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(Path::new("a.txt"));
        app.open_tab(Path::new("b.txt"));
        app.select(0);
        app.preferences.auto_save = AutoSave::AfterDelay;
        app.auto_save_tabs(&ctx);

        let input = egui::RawInput {
            events: [
                (egui::Key::D, egui::Modifiers::COMMAND),
                (egui::Key::Tab, egui::Modifiers::CTRL),
            ]
            .into_iter()
            .map(|(key, modifiers)| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            })
            .collect(),
            ..Default::default()
        };
        let _ = ctx.run_ui_quiet(input, |ui| {
            let ctx = &ui.ctx().clone();
            let editor = editor_id(Some(&root), Path::new("a.txt"));
            ctx.memory_mut(|memory| memory.request_focus(editor));
            app.shortcuts(ctx);
            app.auto_save_tabs(ctx);
        });
        assert_eq!(app.active, Some(1));
        assert_eq!(app.tabs[0].text, "a\na\n");
        assert_eq!(app.tabs[0].changes, 1);
        assert_eq!(app.tabs[1].changes, 0);
        assert_eq!(fs::read_to_string(&first)?, "a\n");
        assert!(app.tabs[0].auto_save.deadline.is_some());
        app.tabs[0].auto_save.deadline = Some(Instant::now());
        app.auto_save_tabs(&ctx);
        crate::save::wait_for_writes(&mut app, &ctx);
        assert_eq!(fs::read_to_string(first)?, "a\na\n");
        Ok(())
    }

    #[test]
    fn server_edits_to_dirty_tabs_require_a_manual_save() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("a.txt");
        fs::write(&file, "a")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&file);
        app.preferences.auto_save = AutoSave::AfterDelay;
        app.tabs[0].text.push('1');
        app.tabs[0].changes += 1;
        app.auto_save_tabs(&ctx);

        let uri = url::Url::from_file_path(&file).map_err(|()| "invalid test file URL")?;
        let edit = serde_json::json!({"changes": {(uri.as_str()): [{
            "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},
            "newText":"b"
        }]}});
        app.apply_server_workspace_edit(&edit)?;
        app.tabs[0].auto_save.deadline = Some(Instant::now());
        app.auto_save_tabs(&ctx);
        assert!(!app.tabs[0].saving());
        assert_eq!(app.tabs[0].text, "b1");
        assert_eq!(fs::read_to_string(&file)?, "a");

        app.save(&ctx);
        assert!(!app.tabs[0].server_edit_requires_save);
        assert_eq!(fs::read_to_string(&file)?, "b1");
        Ok(())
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
        crate::save::wait_for_writes(&mut app, &ctx);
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
        crate::save::wait_for_writes(&mut app, &ctx);
        assert_eq!(fs::read_to_string(root.join("a.txt"))?, "external edit");
        assert_eq!(app.tabs[0].text, "a12");
        assert!(app.tabs[0].dirty());
        Ok(())
    }
}
