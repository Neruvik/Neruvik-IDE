//! Manual and automatic saves, including the wait for format-on-save replies.

use crate::{language, name, preferences::AutoSave, workspace, App, Closing};
use egui::Context;
use serde_json::{json, Value};
use std::{
    fs, io,
    time::{Duration, Instant},
};

/// How long a save waits for the server to format the file before saving it as it is.
const FORMAT_WAIT: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveTrigger {
    Manual,
    Automatic,
}

/// A save waiting for a formatter response for a specific document revision.
pub(super) struct PendingSave {
    id: u64,
    changes: u64,
    deadline: Instant,
    trigger: SaveTrigger,
}

impl App {
    /// Manual and automatic saves use the same formatting and disk checks.
    pub(super) fn save(&mut self, ctx: &Context) {
        if let Some(index) = self.active {
            self.save_tab(index, ctx, SaveTrigger::Manual);
        }
    }

    pub(super) fn save_automatically(&mut self, index: usize, ctx: &Context) {
        self.save_tab(index, ctx, SaveTrigger::Automatic);
    }

    fn save_tab(&mut self, index: usize, ctx: &Context, trigger: SaveTrigger) {
        let tab = &mut self.tabs[index];
        tab.auto_save
            .attempted(self.preferences.auto_save, tab.changes);
        if let Some(pending) = tab
            .pending_save
            .as_mut()
            .filter(|pending| pending.changes == tab.changes)
        {
            if trigger == SaveTrigger::Manual {
                pending.trigger = trigger;
            }
            return;
        }
        // An autosave of a newer revision must still honor an outstanding explicit save.
        let trigger = tab.pending_save.take().map_or(trigger, |pending| {
            if pending.trigger == SaveTrigger::Manual {
                SaveTrigger::Manual
            } else {
                trigger
            }
        });
        let format_request = self
            .preferences
            .format_on_save
            .then(|| self.request_save_formatting(index))
            .flatten();
        if let Some(id) = format_request {
            let tab = &mut self.tabs[index];
            tab.pending_save = Some(PendingSave {
                id,
                changes: tab.changes,
                deadline: Instant::now() + FORMAT_WAIT,
                trigger,
            });
            ctx.request_repaint_after(FORMAT_WAIT);
        } else {
            self.save_now(index, None);
        }
    }

    /// Formatting replies are tied to the saved document, independent of editor focus.
    pub(super) fn finish_formatted_save(&mut self, id: u64, message: &Value) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| {
            tab.pending_save
                .as_ref()
                .is_some_and(|pending| pending.id == id)
        }) else {
            return false;
        };
        self.finish_save(index, Some(message));
        true
    }

    fn finish_save(&mut self, index: usize, message: Option<&Value>) {
        let tab = &mut self.tabs[index];
        let Some(pending) = tab.pending_save.take() else {
            return;
        };
        if pending.trigger == SaveTrigger::Automatic
            && (self.closing != Closing::No || self.preferences.auto_save == AutoSave::Off)
        {
            tab.auto_save = crate::autosave::State::default();
            return;
        }
        if pending.changes == tab.changes {
            let formatted = match message {
                Some(message) => match message.get("result") {
                    Some(result) => self.formatting_text(index, result),
                    None => Err(message["error"]["message"]
                        .as_str()
                        .map_or_else(|| t!("app.status.server_error").into_owned(), str::to_owned)),
                },
                None => Err(t!("code_actions.error.no_response").into_owned()),
            };
            match formatted {
                Ok(text) => {
                    self.save_now(index, text);
                }
                Err(error) => {
                    if self.save_now(index, None) {
                        self.status
                            .push_str(&t!("code_actions.status.unformatted", error = error));
                    }
                }
            }
        } else if pending.trigger == SaveTrigger::Manual && tab.dirty() {
            // Honor the explicit save without applying edits made for an older revision.
            self.save_now(index, None);
        }
    }

    /// Save as-is when the formatter does not respond before its deadline.
    pub(super) fn poll_pending_saves(&mut self, ctx: &Context) {
        let now = Instant::now();
        for index in 0..self.tabs.len() {
            if let Some(pending) = &self.tabs[index].pending_save {
                if pending.deadline <= now {
                    self.finish_save(index, None);
                } else {
                    ctx.request_repaint_after(pending.deadline - now);
                }
            }
        }
    }

    /// Write the buffer or the formatter's proposed text to disk.
    fn save_now(&mut self, index: usize, formatted: Option<String>) -> bool {
        let Some(workspace) = &self.workspace else {
            return false;
        };
        let tab = &mut self.tabs[index];
        let full = workspace.root().join(&tab.relative);
        let result = (|| -> io::Result<String> {
            let physical = dunce::canonicalize(&full)?;
            if physical != full || fs::read_to_string(&full)? != tab.disk {
                return Err(io::Error::other(t!("app.error.changed_on_disk")));
            }
            let text = formatted.as_deref().unwrap_or(&tab.text);
            let disk = tab.on_disk(text);
            workspace::write_atomic(&full, disk.as_bytes())?;
            Ok(disk)
        })();
        let server = result.as_ref().ok().and_then(|_| {
            if tab.external() {
                return None;
            }
            let (lang, command) = language::server(&tab.relative)?;
            let key = if self.custom_lsp && workspace.settings.language_servers.contains_key(lang) {
                lang
            } else {
                command[0]
            };
            Some((lang, key))
        });
        if result.is_ok() {
            if let Some(text) = formatted {
                self.apply_formatted_text(index, text);
            }
        }
        let tab = &mut self.tabs[index];
        tab.auto_save
            .attempted(self.preferences.auto_save, tab.changes);
        match result {
            Ok(disk) => {
                tab.saved.clone_from(&tab.text);
                tab.disk = disk;
                if let Some((lang, key)) = server {
                    if let Some(client) = self.clients.get_mut(key).filter(|client| client.ready) {
                        if let Ok(uri) = client.sync(&full, lang, &tab.text) {
                            let _ = client.send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri},"text":tab.text}}));
                        }
                    }
                }
                self.status = t!("app.status.saved", name = name(&tab.relative)).into_owned();
                self.git.wanted = true;
                self.make = None;
                self.http.collection = None;
                true
            }
            Err(error) => {
                self.status = format!("{} · {error}", name(&tab.relative));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PendingSave, SaveTrigger, FORMAT_WAIT};
    use crate::{preferences::AutoSave, App, Closing};
    use egui::Context;
    use serde_json::json;
    use std::time::Instant;

    #[test]
    fn formatting_reply_saves_its_tab_and_rejects_stale_edits() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let first = root.join("first.rs");
        let second = root.join("second.rs");
        std::fs::write(&first, "fn a() { /* original */ }")?;
        std::fs::write(&second, "fn b() {}")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&first);
        app.open_tab(&second);
        app.preferences.auto_save = AutoSave::AfterDelay;
        let message = json!({"result": [
            {"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":6}},
             "newText":" "}
        ]});
        let tab = &mut app.tabs[0];
        tab.text = "fn a(){}".into();
        tab.changes += 1;
        tab.pending_save = Some(PendingSave {
            id: 1,
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        assert!(app.finish_formatted_save(1, &message));
        assert_eq!(std::fs::read_to_string(&first)?, "fn a() {}");
        assert_eq!(app.tabs[0].text, "fn a() {}");
        assert!(!app.tabs[0].dirty());
        assert_eq!(app.tabs[1].text, "fn b() {}");
        assert_eq!(app.active, Some(1));

        let tab = &mut app.tabs[0];
        tab.pending_save = Some(PendingSave {
            id: 2,
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        tab.text.push_str(" // newer edit");
        tab.changes += 1;
        assert!(app.finish_formatted_save(2, &message));
        assert_eq!(std::fs::read_to_string(&first)?, "fn a() {}");
        assert_eq!(app.tabs[0].text, "fn a() {} // newer edit");
        assert!(app.tabs[0].dirty());

        let tab = &mut app.tabs[0];
        tab.pending_save = Some(PendingSave {
            id: 3,
            changes: tab.changes,
            deadline: Instant::now(),
            trigger: SaveTrigger::Automatic,
        });
        app.poll_pending_saves(&ctx);
        assert_eq!(std::fs::read_to_string(&first)?, "fn a() {} // newer edit");
        assert!(app
            .status
            .contains(t!("code_actions.error.no_response").as_ref()));
        assert!(!app.finish_formatted_save(3, &message));
        assert!(!app.tabs[0].dirty());

        let tab = &mut app.tabs[0];
        tab.text = "fn a(){}".into();
        tab.changes += 1;
        tab.pending_save = Some(PendingSave {
            id: 4,
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        let malformed = json!({"result": [
            {"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":6}},
             "newText":" "},
            {"newText":"missing range"}
        ]});
        assert!(app.finish_formatted_save(4, &malformed));
        assert_eq!(std::fs::read_to_string(&first)?, "fn a(){}");
        assert_eq!(app.tabs[0].text, "fn a(){}");
        assert!(app
            .status
            .contains(t!("code_actions.error.invalid_range", error = "").trim_end()));
        Ok(())
    }

    #[test]
    fn automatic_formatting_preserves_buffer_when_save_conflicts() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("main.rs");
        std::fs::write(&file, "fn main() {}")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&file);
        app.preferences.auto_save = AutoSave::AfterDelay;
        let tab = &mut app.tabs[0];
        tab.text = "fn main(){}".into();
        tab.changes += 1;
        tab.pending_save = Some(PendingSave {
            id: 1,
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        std::fs::write(&file, "// changed on disk")?;
        let message = json!({"result": [
            {"range":{"start":{"line":0,"character":9},"end":{"line":0,"character":9}},
             "newText":" "}
        ]});
        assert!(app.finish_formatted_save(1, &message));
        assert_eq!(std::fs::read_to_string(&file)?, "// changed on disk");
        assert_eq!(app.tabs[0].text, "fn main(){}");
        assert!(app.tabs[0].dirty());
        Ok(())
    }

    #[test]
    fn automatic_save_does_not_finish_while_closing_or_disabled() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("main.rs");
        std::fs::write(&file, "fn main() {}")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&file);
        app.tabs[0].text.push(' ');
        app.tabs[0].changes += 1;
        for (closing, mode) in [
            (Closing::Asking, AutoSave::AfterDelay),
            (Closing::No, AutoSave::Off),
        ] {
            app.closing = closing;
            app.preferences.auto_save = mode;
            let tab = &mut app.tabs[0];
            tab.pending_save = Some(PendingSave {
                id: 1,
                changes: tab.changes,
                deadline: Instant::now(),
                trigger: SaveTrigger::Automatic,
            });
            if closing == Closing::Asking {
                assert!(app.finish_formatted_save(1, &json!({"result": null})));
            } else {
                app.poll_pending_saves(&ctx);
            }
            assert!(app.tabs[0].pending_save.is_none());
            assert!(app.tabs[0].dirty());
            assert_eq!(std::fs::read_to_string(&file)?, "fn main() {}");
        }
        Ok(())
    }
}
