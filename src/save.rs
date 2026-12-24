//! Manual and automatic saves, including the wait for format-on-save replies.

use crate::app::document::FileText;
use crate::watch::Outside;
use crate::{App, Closing, name, preferences::AutoSave, workspace};
use egui::Context;
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

/// How long a save waits for the server to format the file before saving it as it is.
const FORMAT_WAIT: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveTrigger {
    Manual,
    Automatic,
}

/// A save waiting for a formatter response for a specific document revision.
pub(super) struct PendingSave {
    id: u64,
    server: String,
    changes: u64,
    deadline: Instant,
    trigger: SaveTrigger,
}

/// A write in progress for this tab, with any save requested while it runs.
pub(super) struct PendingWrite {
    pub(super) changes: u64,
    disk_generation: u64,
    pub(super) reload_revision: Option<u64>,
    result: Receiver<io::Result<SaveSnapshot>>,
    follow_up: Option<(SaveTrigger, u64)>,
}

pub(super) struct SaveSnapshot {
    /// What is written.
    pub(super) file: FileText,
    pub(super) previous_disk: Vec<u8>,
    pub(super) formatted: bool,
    pub(super) warning: Option<String>,
    pub(super) conflict: String,
}

struct WriteJob {
    path: PathBuf,
    snapshot: SaveSnapshot,
    result: Sender<io::Result<SaveSnapshot>>,
    ctx: Context,
}

/// The project writes accepted autosave snapshots in order on one background thread.
#[derive(Default)]
pub(super) struct Writer(Option<Sender<WriteJob>>);

impl Writer {
    pub(super) fn queue(
        &mut self,
        path: PathBuf,
        snapshot: SaveSnapshot,
        ctx: &Context,
    ) -> io::Result<Receiver<io::Result<SaveSnapshot>>> {
        let (sender, receiver) = mpsc::channel();
        self.enqueue(WriteJob {
            path,
            snapshot,
            result: sender,
            ctx: ctx.clone(),
        })?;
        Ok(receiver)
    }

    fn enqueue(&mut self, job: WriteJob) -> io::Result<()> {
        if self.0.is_none() {
            let (sender, jobs) = mpsc::channel::<WriteJob>();
            thread::Builder::new().spawn(move || {
                for job in jobs {
                    let _ = job.result.send(job.snapshot.write(&job.path));
                    job.ctx.request_repaint();
                }
            })?;
            self.0 = Some(sender);
        }
        let Some(sender) = &self.0 else {
            return Err(io::Error::other("autosave writer was not started"));
        };
        if let Err(error) = sender.send(job) {
            self.0 = None;
            return Err(io::Error::other(error.to_string()));
        }
        Ok(())
    }
}

impl SaveSnapshot {
    pub(super) fn write(self, full: &Path) -> io::Result<Self> {
        let check_path = || {
            if dunce::canonicalize(full)? != full {
                return Err(io::Error::other(self.conflict.clone()));
            }
            Ok(())
        };
        check_path()?;
        workspace::write_atomic_checked(full, &self.file.disk, || {
            check_path()?;
            if fs::read(full)? != self.previous_disk {
                return Err(io::Error::other(self.conflict.clone()));
            }
            Ok(())
        })?;
        Ok(self)
    }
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
        if !self.tabs[index].editable() {
            if trigger == SaveTrigger::Manual {
                self.status = t!("large_file.status.read_only").into_owned();
            }
            return;
        }
        match (&self.tabs[index].outside, trigger) {
            // Whose version stays is for the person to say.
            (Some(_), SaveTrigger::Automatic) => return,
            (Some(Outside::Deleted), SaveTrigger::Manual) => {
                self.save_deleted(index, ctx);
                return;
            }
            _ => {}
        }
        let tab = &mut self.tabs[index];
        tab.auto_save
            .attempted(self.preferences.auto_save, tab.changes);
        if let Some(write) = &mut tab.pending_write {
            if trigger == SaveTrigger::Manual
                || !matches!(write.follow_up, Some((SaveTrigger::Manual, _)))
            {
                write.follow_up = Some((trigger, tab.changes));
            }
            return;
        }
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
        let format_request = if self.preferences.format_on_save {
            if self.format_locally(index) {
                Ok(None)
            } else {
                self.request_save_formatting(index)
            }
        } else {
            Ok(None)
        };
        match format_request {
            Ok(Some((server, id))) => {
                let tab = &mut self.tabs[index];
                tab.pending_save = Some(PendingSave {
                    id,
                    server,
                    changes: tab.changes,
                    deadline: Instant::now() + FORMAT_WAIT,
                    trigger,
                });
                ctx.request_repaint_after(FORMAT_WAIT);
            }
            Ok(None) => self.save_now(index, ctx, trigger, None, None),
            Err(error) => self.save_now(index, ctx, trigger, None, Some(error.to_string())),
        }
    }

    /// Formatting replies are tied to the saved document, independent of editor focus.
    pub(super) fn finish_formatted_save(
        &mut self,
        server: &str,
        id: u64,
        message: &Value,
        ctx: &Context,
    ) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| {
            tab.pending_save
                .as_ref()
                .is_some_and(|pending| pending.id == id)
        }) else {
            return false;
        };
        if self.tabs[index]
            .pending_save
            .as_ref()
            .is_some_and(|pending| pending.server == server)
        {
            self.finish_save(index, Some(message), ctx);
        }
        true
    }

    fn finish_save(&mut self, index: usize, message: Option<&Value>, ctx: &Context) {
        let tab = &mut self.tabs[index];
        let Some(pending) = tab.pending_save.take() else {
            return;
        };
        if pending.trigger == SaveTrigger::Automatic
            && (self.closing != Closing::No
                || self.preferences.auto_save == AutoSave::Off
                || tab.server_edit_requires_save)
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
                    self.save_now(index, ctx, pending.trigger, text, None);
                }
                Err(error) => {
                    self.save_now(index, ctx, pending.trigger, None, Some(error));
                }
            }
        } else if pending.trigger == SaveTrigger::Manual && tab.dirty() {
            // Honor the explicit save without applying edits made for an older revision.
            self.save_now(index, ctx, pending.trigger, None, None);
        }
    }

    /// Save as-is when the formatter does not respond before its deadline.
    pub(super) fn poll_pending_saves(&mut self, ctx: &Context) {
        let now = Instant::now();
        for index in 0..self.tabs.len() {
            self.poll_save_write(index, ctx);
            if let Some(pending) = &self.tabs[index].pending_save {
                if pending.deadline <= now {
                    self.finish_save(index, None, ctx);
                } else {
                    ctx.request_repaint_after(pending.deadline - now);
                }
            }
        }
    }

    fn save_now(
        &mut self,
        index: usize,
        ctx: &Context,
        trigger: SaveTrigger,
        formatted: Option<String>,
        warning: Option<String>,
    ) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let full = workspace.root().join(&tab.relative);
        let changes = tab.changes;
        let disk_generation = tab.disk_generation;
        let is_formatted = formatted.is_some();
        let text = formatted.unwrap_or_else(|| tab.text.clone());
        let file = match tab.format.encode(&text) {
            Ok(disk) => FileText {
                text,
                disk,
                format: tab.format,
            },
            Err(error) => {
                self.complete_write(index, changes, Err(io::Error::other(error)), ctx);
                return;
            }
        };
        let snapshot = SaveSnapshot {
            file,
            previous_disk: tab.disk.clone(),
            formatted: is_formatted,
            warning,
            conflict: t!("app.error.changed_on_disk").into_owned(),
        };
        if trigger == SaveTrigger::Manual {
            let result = snapshot.write(&full);
            self.complete_write(index, changes, result, ctx);
            return;
        }

        match self.save_writer.queue(full, snapshot, ctx) {
            Ok(result) => {
                self.tabs[index].pending_write = Some(PendingWrite {
                    changes,
                    disk_generation,
                    reload_revision: None,
                    result,
                    follow_up: None,
                });
            }
            Err(error) => self.complete_write(index, changes, Err(error), ctx),
        }
    }

    fn poll_save_write(&mut self, index: usize, ctx: &Context) {
        let Some(write) = &self.tabs[index].pending_write else {
            return;
        };
        let result = match write.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(error @ TryRecvError::Disconnected) => Err(io::Error::other(error)),
        };
        let changes = write.changes;
        let disk_generation = write.disk_generation;
        let follow_up = write.follow_up;
        let reload_revision = write.reload_revision;
        self.tabs[index].pending_write = None;
        // A deferred reload reads the disk after the worker finishes, so an external
        // change after the write takes precedence over that write's result.
        let reloaded = reload_revision
            .is_some_and(|revision| self.reconcile_save_reload(index, revision, &result));
        if !reloaded && self.tabs[index].disk_generation == disk_generation {
            self.complete_write(index, changes, result, ctx);
        }
        let tab = &self.tabs[index];
        match follow_up {
            Some((SaveTrigger::Manual, _)) => self.save_tab(index, ctx, SaveTrigger::Manual),
            Some((SaveTrigger::Automatic, revision))
                if revision == tab.changes
                    && self.closing == Closing::No
                    && self.preferences.auto_save != AutoSave::Off
                    && !tab.server_edit_requires_save
                    && tab.dirty() =>
            {
                self.save_automatically(index, ctx);
            }
            _ => {}
        }
    }

    fn reconcile_save_reload(
        &mut self,
        index: usize,
        revision: u64,
        result: &io::Result<SaveSnapshot>,
    ) -> bool {
        let Some(workspace) = &self.workspace else {
            return false;
        };
        let tab = &mut self.tabs[index];
        let disk = match fs::read(workspace.root().join(&tab.relative)) {
            Ok(disk) => disk,
            Err(error) => {
                self.status = format!("{} · {error}", name(&tab.relative));
                return true;
            }
        };
        if result
            .as_ref()
            .is_ok_and(|written| written.file.disk == disk)
            || (result.is_err() && tab.disk == disk)
        {
            return false;
        }
        let file = match FileText::from_disk_like(disk, tab.format.encoding) {
            Ok(file) => file,
            Err(error) => {
                self.status = format!("{} · {}", name(&tab.relative), error);
                return true;
            }
        };
        if tab.changes == revision {
            tab.set_disk_text(file);
            if self.active == Some(index) {
                self.reset_suggestions();
            }
        } else {
            tab.set_disk_baseline(file);
        }
        true
    }

    fn complete_write(
        &mut self,
        index: usize,
        changes: u64,
        result: io::Result<SaveSnapshot>,
        ctx: &Context,
    ) {
        let written = match result {
            Ok(written) => written,
            Err(error) => {
                self.status = format!("{} · {error}", name(&self.tabs[index].relative));
                // It may have changed on disk: offer what to do about it.
                self.check_tab(index, ctx);
                return;
            }
        };
        if self.tabs[index].changes == changes {
            if written.formatted {
                self.apply_formatted_text(index, written.file.text.clone());
            }
            let tab = &mut self.tabs[index];
            tab.server_edit_requires_save = false;
            tab.auto_save
                .attempted(self.preferences.auto_save, tab.changes);
        }

        let server = self.ready_server(index);
        let tab = &mut self.tabs[index];
        tab.set_disk_baseline(written.file);
        if let (Some((lang, key)), Some(workspace)) = (server, &self.workspace) {
            let full = workspace.root().join(&tab.relative);
            if let Some(client) = self.clients.get_mut(&key)
                && let Ok(uri) = client.sync(&full, lang, &tab.text)
            {
                let _ = client.send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri},"text":tab.saved}}));
            }
        }
        self.status = t!("app.status.saved", name = name(&tab.relative)).into_owned();
        if let Some(error) = written.warning {
            self.status
                .push_str(&t!("code_actions.status.unformatted", error = error));
        }
        self.git.wanted = true;
        self.make = None;
        self.http.collection = None;
    }
}

#[cfg(test)]
pub(super) fn wait_for_writes(app: &mut App, ctx: &Context) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.tabs.iter().any(|tab| tab.pending_write.is_some()) {
        assert!(Instant::now() < deadline, "autosave write did not finish");
        app.poll_pending_saves(ctx);
        thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::{FORMAT_WAIT, PendingSave, SaveTrigger, wait_for_writes};
    use crate::{App, Closing, preferences::AutoSave};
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
            server: "rust-analyzer".into(),
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        assert!(app.finish_formatted_save("other-server", 1, &message, &ctx));
        assert!(app.tabs[0].pending_save.is_some());
        assert!(app.tabs[0].pending_write.is_none());
        app.editor_view_mut()
            .expect("a file is open")
            .completion
            .items
            .push(crate::completion::Item::Server(
                json!({"label": "active suggestion"}),
            ));
        assert!(app.finish_formatted_save("rust-analyzer", 1, &message, &ctx));
        wait_for_writes(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(&first)?, "fn a() {}");
        assert_eq!(
            app.editor_view_mut()
                .expect("a file is open")
                .completion
                .items
                .len(),
            1
        );
        assert_eq!(app.tabs[0].text, "fn a() {}");
        assert!(!app.tabs[0].dirty());
        assert_eq!(app.tabs[1].text, "fn b() {}");
        assert_eq!(app.active, Some(1));

        let tab = &mut app.tabs[0];
        tab.pending_save = Some(PendingSave {
            id: 2,
            server: "rust-analyzer".into(),
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        tab.text.push_str(" // newer edit");
        tab.changes += 1;
        assert!(app.finish_formatted_save("rust-analyzer", 2, &message, &ctx));
        assert_eq!(std::fs::read_to_string(&first)?, "fn a() {}");
        assert_eq!(app.tabs[0].text, "fn a() {} // newer edit");
        assert!(app.tabs[0].dirty());

        let tab = &mut app.tabs[0];
        tab.pending_save = Some(PendingSave {
            id: 3,
            server: "rust-analyzer".into(),
            changes: tab.changes,
            deadline: Instant::now(),
            trigger: SaveTrigger::Automatic,
        });
        app.poll_pending_saves(&ctx);
        wait_for_writes(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(&first)?, "fn a() {} // newer edit");
        assert!(
            app.status
                .contains(t!("code_actions.error.no_response").as_ref())
        );
        assert!(!app.finish_formatted_save("rust-analyzer", 3, &message, &ctx));
        assert!(!app.tabs[0].dirty());

        let tab = &mut app.tabs[0];
        tab.text = "fn a(){}".into();
        tab.changes += 1;
        tab.pending_save = Some(PendingSave {
            id: 4,
            server: "rust-analyzer".into(),
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        let malformed = json!({"result": [
            {"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":6}},
             "newText":" "},
            {"newText":"missing range"}
        ]});
        assert!(app.finish_formatted_save("rust-analyzer", 4, &malformed, &ctx));
        wait_for_writes(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(&first)?, "fn a(){}");
        assert_eq!(app.tabs[0].text, "fn a(){}");
        assert!(
            app.status
                .contains(t!("code_actions.error.invalid_range", error = "").trim_end())
        );
        Ok(())
    }

    #[test]
    fn active_formatting_clears_suggestions_and_keeps_later_edits() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("notes.txt");
        std::fs::write(&file, "original")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&file);
        app.preferences.auto_save = AutoSave::AfterDelay;
        app.editor_view_mut()
            .expect("a file is open")
            .completion
            .items
            .push(crate::completion::Item::Server(json!({"label": "stale"})));
        app.save_now(
            0,
            &ctx,
            SaveTrigger::Automatic,
            Some("formatted".into()),
            None,
        );
        wait_for_writes(&mut app, &ctx);
        assert_eq!(app.tabs[0].text, "formatted");
        assert!(
            app.editor_view_mut()
                .expect("a file is open")
                .completion
                .items
                .is_empty()
        );

        app.tabs[0].text.push('!');
        app.tabs[0].changes += 1;
        app.save_now(
            0,
            &ctx,
            SaveTrigger::Automatic,
            Some("older revision".into()),
            None,
        );
        app.tabs[0].text.push_str(" newer edit");
        app.tabs[0].changes += 1;
        wait_for_writes(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(&file)?, "older revision");
        assert_eq!(app.tabs[0].text, "formatted! newer edit");
        assert!(app.tabs[0].dirty());

        app.save(&ctx);
        assert_eq!(std::fs::read_to_string(&file)?, "formatted! newer edit");
        Ok(())
    }

    #[test]
    fn delayed_autosave_completion_preserves_a_reloaded_disk_snapshot() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("notes.txt");
        std::fs::write(&file, "original")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&file);
        app.preferences.auto_save = AutoSave::AfterDelay;
        app.tabs[0].text = "edited".into();
        app.tabs[0].changes += 1;
        app.save_automatically(0, &ctx);

        // Hold the worker's result until the editor has reloaded and edited the file.
        let write = app.tabs[0].pending_write.as_mut().expect("autosave queued");
        let written = write
            .result
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(std::io::Error::other)??;
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok(written)).expect("result receiver is open");
        write.result = receiver;
        assert_eq!(std::fs::read_to_string(&file)?, "edited");

        // A Git discard can reload the same bytes as the original disk snapshot.
        let tab = &mut app.tabs[0];
        tab.text = "original".into();
        tab.changes += 1;
        std::fs::write(&file, "original")?;
        tab.reload(&file)?;
        tab.text = "edited".into();
        tab.changes += 1;
        app.poll_pending_saves(&ctx);

        assert!(!app.tabs[0].saving());
        assert_eq!(app.tabs[0].disk, b"original");
        assert_eq!(app.tabs[0].saved, "original");
        assert_eq!(app.tabs[0].text, "edited");
        assert!(app.tabs[0].dirty());
        app.save(&ctx);
        assert_eq!(std::fs::read_to_string(&file)?, "edited");
        assert!(!app.tabs[0].dirty());
        Ok(())
    }

    #[test]
    fn close_all_leaves_every_tab_open_while_a_save_is_pending() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(temp.path(), &ctx);
        for name in ["first.rs", "second.rs"] {
            std::fs::write(temp.path().join(name), "")?;
            app.open_tab(std::path::Path::new(name));
        }
        app.tabs[0].pending_save = Some(PendingSave {
            id: 1,
            server: "rust-analyzer".into(),
            changes: 0,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Manual,
        });
        app.close_files(0..app.tabs.len());
        assert_eq!(app.tabs.len(), 2);
        assert!(app.closing == Closing::No);
        Ok(())
    }

    #[test]
    fn reload_waits_for_a_queued_save_and_keeps_the_undo_dirty() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("notes.txt");
        std::fs::write(&file, "original")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&file);
        let tab = &mut app.tabs[0];
        let (sender, result) = std::sync::mpsc::channel();
        tab.pending_write = Some(super::PendingWrite {
            changes: 1,
            disk_generation: tab.disk_generation,
            reload_revision: None,
            result,
            follow_up: None,
        });
        // The user undoes an edit while its autosave is queued.
        tab.changes = 2;
        tab.reload(&file)?;
        let written = super::SaveSnapshot {
            file: "edited".into(),
            previous_disk: "original".into(),
            formatted: false,
            warning: None,
            conflict: t!("app.error.changed_on_disk").into_owned(),
        }
        .write(&file)?;
        sender.send(Ok(written)).expect("result receiver is open");
        app.poll_pending_saves(&ctx);

        let tab = &app.tabs[0];
        assert!(!tab.saving());
        assert_eq!(tab.disk, b"edited");
        assert_eq!(tab.saved, "edited");
        assert_eq!(tab.text, "original");
        assert!(tab.dirty());
        app.save(&ctx);
        assert_eq!(std::fs::read_to_string(file)?, "original");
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
            server: "rust-analyzer".into(),
            changes: tab.changes,
            deadline: Instant::now() + FORMAT_WAIT,
            trigger: SaveTrigger::Automatic,
        });
        std::fs::write(&file, "// changed on disk")?;
        let message = json!({"result": [
            {"range":{"start":{"line":0,"character":9},"end":{"line":0,"character":9}},
             "newText":" "}
        ]});
        assert!(app.finish_formatted_save("rust-analyzer", 1, &message, &ctx));
        wait_for_writes(&mut app, &ctx);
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
                server: "rust-analyzer".into(),
                changes: tab.changes,
                deadline: Instant::now(),
                trigger: SaveTrigger::Automatic,
            });
            if app.closing == Closing::Asking {
                assert!(app.finish_formatted_save(
                    "rust-analyzer",
                    1,
                    &json!({"result": null}),
                    &ctx
                ));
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
