//! Requests to the language servers, their replies, and starting them again.

use crate::{
    App, Client, Dock, Document, Operation, Request, Settings, Waiting, code_actions, completion,
    documentation, folding, formatting, language, tools, ui,
};
use egui::Context;
use serde_json::{Value, json};
use std::{io, path::Path, sync::mpsc::TryRecvError, time::Instant};

/// How many times quiet requests start a server again after it stopped on its own.
const MAX_RESTARTS: u32 = 3;

/// Send the unsaved text of the other project tabs that `key`'s server handles, so it
/// answers project-wide questions from what is on screen. `custom` is the project's
/// settings when it configures its own servers.
/// Whether a server in this state can be asked for folding ranges: one that is not told
/// about edits (`sync_kind` 0) would answer for the text it last saw.
pub(crate) fn reports_folding_with(ready: bool, capabilities: &Value, sync_kind: u64) -> bool {
    ready
        && sync_kind != 0
        && !matches!(
            capabilities["foldingRangeProvider"],
            Value::Null | Value::Bool(false)
        )
}

fn sync_others(
    client: &mut Client,
    tabs: &[Document],
    current: &Document,
    root: &Path,
    key: &str,
    custom: Option<&Settings>,
) -> io::Result<()> {
    let others = tabs
        .iter()
        .filter(|other| other.dirty() && !other.external() && other.relative != current.relative);
    for other in others {
        let Some((language, command)) = language::server(&other.relative) else {
            continue;
        };
        let same =
            if custom.is_some_and(|settings| settings.language_servers.contains_key(language)) {
                language == key
            } else {
                command[0] == key
            };
        if same {
            client.sync(&root.join(&other.relative), language, &other.text)?;
        }
    }
    Ok(())
}

/// What the status bar says about a language server's error reply.
pub(crate) fn server_error(error: &Value) -> String {
    error["message"]
        .as_str()
        .map_or_else(|| t!("app.status.server_error").into_owned(), str::to_owned)
}

/// Start a language server, or say why it did not start.
fn start_server(
    enabled: bool,
    root: &Path,
    key: &str,
    command: &[String],
    ctx: &Context,
) -> Result<Client, String> {
    if !enabled {
        return Err(t!("lsp.disabled").into_owned());
    }
    Client::start(root, key, command, ctx.clone()).map_err(|error| {
        if command.first().is_some_and(|program| program == "phpactor") {
            t!("lsp.phpactor_start_failed", error = error).into_owned()
        } else {
            t!("lsp.start_failed", key = key, error = error).into_owned()
        }
    })
}

fn request_language(
    tab: &Document,
    quiet: bool,
    status: &mut String,
) -> Option<(&'static str, &'static [&'static str])> {
    let server = (!tab.external())
        .then(|| language::server(&tab.relative))
        .flatten();
    if server.is_none() && !quiet {
        *status = if tab.external() {
            t!("app.status.no_server_external").into_owned()
        } else {
            t!("app.status.no_server").into_owned()
        };
    }
    server
}

impl App {
    pub(crate) fn ready_server(&self, index: usize) -> Option<(&'static str, String)> {
        let tab = &self.tabs[index];
        if tab.external() || !tab.editable() {
            return None;
        }
        let (lang, default) = language::server(&tab.relative)?;
        let key = self.server_key(&tab.relative, default[0]);
        self.clients
            .get(&key)
            .filter(|client| client.ready)
            .map(|_| (lang, key))
    }

    pub(crate) fn server_key(&self, path: &Path, default: &str) -> String {
        if !self.custom_lsp {
            return default.into();
        }
        language::server(path)
            .and_then(|(lang, _)| {
                self.workspace
                    .as_ref()?
                    .settings
                    .language_servers
                    .get(lang)
                    .map(|_| lang.to_owned())
            })
            .unwrap_or_else(|| default.to_owned())
    }

    /// Handle what the language servers sent: diagnostics, their requests, and replies.
    pub(crate) fn poll_language_servers(&mut self, ctx: &Context) {
        let mut messages = Vec::new();
        let mut dead = Vec::new();
        for (key, client) in &mut self.clients {
            loop {
                match client.messages.try_recv() {
                    Ok(message) => messages.push((key.clone(), message)),
                    Err(TryRecvError::Disconnected) => {
                        dead.push(key.clone());
                        break;
                    }
                    Err(TryRecvError::Empty) => {
                        // A helper process can keep the output open after a crash.
                        if client.exited() {
                            dead.push(key.clone());
                        } else if client.exiting() {
                            ctx.request_repaint_after(language::EXIT_GRACE);
                        }
                        break;
                    }
                }
            }
        }
        let mut retry = None;
        let mut unusable = Vec::new();
        for (key, message) in messages {
            if let Some(method) = message["method"].as_str() {
                self.server_message(&key, method, &message);
            } else if message["id"].as_u64() == Some(0) {
                match self.server_initialized(&key, &message) {
                    Ok(queued) => retry = queued.or(retry),
                    Err(()) => unusable.push(key),
                }
            } else if let Some(id) = message["id"].as_u64() {
                if self.finish_formatted_save(&key, id, &message, ctx)
                    || self.item_resolved(&key, id, &message)
                {
                    continue;
                }
                if let Some(pending) = self.trace.pending.remove(&id) {
                    self.trace.receive(&pending, &message);
                } else {
                    self.reply(&key, id, &message);
                }
            }
        }
        for key in unusable {
            self.forget_server(&key);
            self.failed_servers.insert(key);
        }
        for key in dead {
            if self.forget_server(&key).is_some() {
                self.server_stopped(&key);
            }
        }
        // A server that answered and then stopped in the same frame is gone: asking it
        // again would start it outside the restart limit.
        if let Some(waiting) = retry.filter(|waiting| self.clients.contains_key(&waiting.server)) {
            self.request(waiting.operation, ctx, waiting.quiet);
        }
    }

    /// The answer `message` of server `key` to request `id`.
    pub(crate) fn reply(&mut self, key: &str, id: u64, message: &Value) {
        // Only the server that was asked answers: another one's ids mean nothing here.
        if let Some(index) = self
            .requests
            .iter()
            .position(|request| request.id == id && request.server == key)
        {
            let request = self.requests.remove(index);
            self.response(&request, message);
        }
    }

    /// The project's language servers were turned on or off: the running ones stop.
    pub(crate) fn servers_changed(&mut self) {
        // What the earlier servers reported must not decide what folds now.
        for tab in &mut self.tabs {
            tab.view.forget_reports();
        }
        self.clients.clear();
        self.failed_servers.clear();
        self.server_crashes.clear();
        self.diagnostics.clear();
        self.requests.clear();
        self.queued = None;
    }

    /// Drop a server and everything waiting for it: its requests, its call hierarchy
    /// lookups, a request queued until it starts, and its diagnostics.
    pub(crate) fn forget_server(&mut self, key: &str) -> Option<Client> {
        let client = self.clients.remove(key)?;
        self.requests.retain(|request| request.server != key);
        if self.trace.server == key && !self.trace.pending.is_empty() {
            self.trace.pending.clear();
            self.trace.error = Some(t!("trace.error.server_stopped").into_owned());
        }
        if self
            .queued
            .as_ref()
            .is_some_and(|waiting| waiting.server == key)
        {
            self.queued = None;
        }
        self.diagnostics.remove(key);
        Some(client)
    }

    /// A server that stopped on its own: quiet requests start it again a few times, then
    /// only an explicit one does.
    fn server_stopped(&mut self, key: &str) {
        let crashes = *self
            .server_crashes
            .entry(key.to_owned())
            .and_modify(|count| *count += 1)
            .or_insert(1);
        let log = self
            .workspace
            .as_ref()
            .map_or_else(String::new, |workspace| {
                let path = language::log_path(workspace.root(), key);
                let path = path.strip_prefix(workspace.root()).unwrap_or(&path);
                t!("app.status.server_log", path = path.display()).into_owned()
            });
        self.status = if crashes > MAX_RESTARTS {
            self.failed_servers.insert(key.to_owned());
            t!(
                "app.status.server_gave_up",
                key = key,
                max = MAX_RESTARTS,
                log = log
            )
            .into_owned()
        } else {
            t!(
                "app.status.server_crashed",
                key = key,
                count = crashes,
                max = MAX_RESTARTS,
                log = log
            )
            .into_owned()
        };
    }

    /// A notification or request from a server: diagnostics are kept, requests answered.
    pub(crate) fn server_message(&mut self, key: &str, method: &str, message: &Value) {
        if method == "textDocument/publishDiagnostics" {
            if let (Ok(uri), Some(diagnostics)) = (
                serde_json::from_value::<url::Url>(message["params"]["uri"].clone()),
                message["params"]["diagnostics"].as_array(),
            ) {
                self.diagnostics.replace(uri, key, diagnostics.clone());
            }
        } else if let Some(id) = message.get("id") {
            let result = match method {
                // A command the server ran changes files, such as a code action's.
                "workspace/applyEdit" => {
                    let applied = self.apply_server_workspace_edit(&message["params"]["edit"]);
                    if let Err(error) = &applied {
                        self.status = format!("Zmiana od serwera: {error}");
                    }
                    json!({"applied": applied.is_ok()})
                }
                "workspace/configuration" => json!(vec![
                    Value::Null;
                    message["params"]["items"]
                        .as_array()
                        .map_or(0, Vec::len)
                ]),
                // Including workspace/workspaceFolders: one root, sent at initialize.
                _ => Value::Null,
            };
            if let Some(client) = self.clients.get_mut(key) {
                let _ = client.send(json!({"id":id,"result":result}));
            }
        }
    }

    /// The reply to initialize: the server is ready, and a request queued until then can
    /// go. An error means the server is unusable.
    fn server_initialized(&mut self, key: &str, message: &Value) -> Result<Option<Waiting>, ()> {
        let Some(client) = self.clients.get_mut(key) else {
            return Ok(None);
        };
        if message.get("error").is_some() {
            self.status = format!("{key}: {}", message["error"]["message"]);
            return Err(());
        }
        client.capabilities = message["result"]["capabilities"].clone();
        let sync = &message["result"]["capabilities"]["textDocumentSync"];
        client.sync_kind = sync
            .as_u64()
            .or_else(|| sync["change"].as_u64())
            .unwrap_or(0);
        client.ready = client
            .send(json!({"method":"initialized","params":{}}))
            .is_ok();
        Ok(
            if client.ready
                && self
                    .queued
                    .as_ref()
                    .is_some_and(|waiting| waiting.server == key)
            {
                self.queued.take()
            } else {
                None
            },
        )
    }

    pub(crate) fn request(&mut self, operation: Operation, ctx: &Context, quiet: bool) {
        let editable = self.active.is_none_or(|index| self.tabs[index].editable());
        if !editable && (quiet || !self.can_edit()) {
            return;
        }
        match operation {
            Operation::Complete
                if self
                    .editor_view()
                    .is_some_and(|view| view.carets.is_multi()) =>
            {
                return;
            }
            Operation::Complete => {
                if self.request_sql_completion(ctx) {
                    return;
                }
                self.request_syntax_completion();
            }
            Operation::Format if self.active.is_some_and(|index| self.format_locally(index)) => {
                return;
            }
            Operation::References | Operation::Implementation => self.reset_suggestions(),
            _ => {}
        }
        self.request_language_server(operation, ctx, quiet);
    }

    pub(crate) fn request_syntax_completion(&mut self) {
        self.clear_completions();
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        let mut items: Vec<_> = completion::Syntax::at_caret(tab)
            .map(completion::Item::Syntax)
            .into_iter()
            .collect();
        items.extend(completion::local_items(self, tab));
        if let Some(view) = self.editor_view_mut() {
            view.completion.index = 0;
            view.completion.scroll_to_selection = true;
            view.completion.items = items;
        }
    }

    /// Keep a request until its server has started. A lookup the editor makes on its own does
    /// not push out what the person asked for.
    fn queue_request(&mut self, server: &str, operation: Operation, quiet: bool) {
        let asked = self
            .queued
            .as_ref()
            .is_some_and(|waiting| waiting.server == server && !waiting.quiet);
        if !(quiet && asked) {
            self.queued = Some(Waiting {
                server: server.to_owned(),
                operation,
                quiet,
            });
        }
    }

    fn request_language_server(&mut self, operation: Operation, ctx: &Context, quiet: bool) {
        let (Some(workspace), Some(index)) = (&self.workspace, self.active) else {
            return;
        };
        let tab = &self.tabs[index];
        let show_local = operation == Operation::Complete && !tab.view.completion.items.is_empty();
        let Some((lang, default)) = request_language(tab, quiet || show_local, &mut self.status)
        else {
            return;
        };
        let key = self.server_key(&tab.relative, default[0]);
        // Never worth starting a server or queueing behind one.
        if operation == Operation::FoldingRange && !self.reports_folding(&key) {
            return;
        }
        if !self.clients.contains_key(&key) {
            if quiet && self.failed_servers.contains(&key) {
                return;
            }
            let command = self
                .custom_lsp
                .then(|| workspace.settings.language_servers.get(lang))
                .flatten()
                .cloned()
                .unwrap_or_else(|| default.iter().map(|arg| (*arg).into()).collect());
            match start_server(self.language_servers, workspace.root(), &key, &command, ctx) {
                Ok(client) => {
                    self.failed_servers.remove(&key);
                    if !quiet {
                        self.server_crashes.remove(&key);
                    }
                    self.clients.insert(key.clone(), client);
                }
                Err(problem) => {
                    self.failed_servers.insert(key.clone());
                    self.status = problem;
                    return;
                }
            }
        }
        let Some(client) = self.clients.get_mut(&key) else {
            return;
        };
        if !client.ready {
            self.queue_request(&key, operation, quiet);
            if !quiet {
                self.status = format!("Uruchamianie {key}…");
            }
            return;
        }
        if operation == Operation::Implementation && !client.supports_implementation() {
            self.status = t!("editor.implementations.unsupported").into_owned();
            return;
        }
        let path = workspace.root().join(&tab.relative);
        let id = self.next_id;
        self.next_id += 1;
        let result = (|| -> io::Result<()> {
            if operation.needs_unsaved_tabs() {
                let custom = self.custom_lsp.then_some(&workspace.settings);
                sync_others(client, &self.tabs, tab, workspace.root(), &key, custom)?;
            }
            let uri = client.sync(&path, lang, &tab.text)?;
            let pos = tab.cursor_position();
            let mut params = json!({"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character}});
            let method = match operation {
                Operation::Complete => "completion",
                Operation::References => {
                    params["context"] = json!({"includeDeclaration":false});
                    "references"
                }
                Operation::Definition => "definition",
                Operation::Implementation => "implementation",
                Operation::Hover => "hover",
                Operation::CallHierarchy => "prepareCallHierarchy",
                Operation::Rename => {
                    params["newName"] = json!(self.rename_to);
                    "rename"
                }
                Operation::CodeActions => {
                    let diagnostics = self.diagnostics.for_server(&uri, &key);
                    params =
                        code_actions::action_params(&uri, &tab.text, tab.view.cursor, diagnostics);
                    "codeAction"
                }
                Operation::Format => {
                    params = formatting::format_params(&uri, self.preferences.indent, tab);
                    "formatting"
                }
                Operation::FoldingRange => {
                    params = json!({"textDocument":{"uri":uri}});
                    "foldingRange"
                }
            };
            client.send(json!({"id":id,"method":format!("textDocument/{method}"),"params":params}))
        })();
        match result {
            Ok(()) => {
                self.requests
                    .retain(|request| request.operation != operation);
                self.requests.push(Request {
                    id,
                    server: key.clone(),
                    operation,
                    path: tab.relative.clone(),
                    place: tab.view.place,
                    changes: tab.changes,
                    cursor: tab.view.cursor,
                    sent: Instant::now(),
                });
                if !quiet {
                    self.status = format!("Zapytanie do {key}…");
                }
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Whether the server of the tab is running, ready and reports folding ranges.
    pub(crate) fn folding_server_ready(&self, index: usize) -> bool {
        let tab = &self.tabs[index];
        let server = (!tab.external()).then(|| language::server(&tab.relative));
        server.flatten().is_some_and(|(_, default)| {
            self.reports_folding(&self.server_key(&tab.relative, default[0]))
        })
    }

    /// Whether a trace can work in the tab. A server starts with the first request, so one
    /// that has not said what it can do yet gets the benefit of the doubt.
    pub(crate) fn can_trace(&self, index: usize) -> bool {
        let tab = &self.tabs[index];
        let server = (!tab.external()).then(|| language::server(&tab.relative));
        server.flatten().is_some_and(|(_, default)| {
            self.clients
                .get(&self.server_key(&tab.relative, default[0]))
                .is_none_or(|client| !client.ready || client.supports_call_hierarchy())
        })
    }

    /// Whether the running server `key` is ready and can report folding ranges.
    fn reports_folding(&self, key: &str) -> bool {
        self.clients.get(key).is_some_and(|client| {
            reports_folding_with(client.ready, &client.capabilities, client.sync_kind)
        })
    }

    /// The blocks a server reported: kept for the file whatever else happened since, as
    /// long as its text is the one they were asked for.
    pub(crate) fn folding_arrived(&mut self, request: &Request, message: &Value) {
        // An error, such as a server still busy with the text, is no answer: the text
        // stays to be asked about again.
        if message.get("error").is_some() {
            return;
        }
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.relative == request.path && tab.changes == request.changes)
        else {
            return;
        };
        let ranges: Vec<(usize, usize)> =
            message["result"]
                .as_array()
                .map_or_else(Vec::new, |ranges| {
                    ranges
                        .iter()
                        .filter_map(|range| {
                            let line = |key: &str| usize::try_from(range[key].as_u64()?).ok();
                            Some((line("startLine")?, line("endLine")?))
                        })
                        .collect()
                });
        // An answer without ranges still ends the asking for this text.
        tab.view
            .report(&tab.text, &folding::from_ranges(&tab.text, &ranges));
    }

    pub(crate) fn response(&mut self, request: &Request, message: &Value) {
        if request.operation == Operation::FoldingRange {
            self.folding_arrived(request, message);
            return;
        }
        let Some(tab) = self.active.map(|index| &mut self.tabs[index]) else {
            return;
        };
        if request.path != tab.relative
            || request.place != tab.view.place
            || request.changes != tab.changes
            || request.cursor != tab.view.cursor
        {
            return;
        }
        if let Some(error) = message.get("error") {
            self.status = server_error(error);
            return;
        }
        let result = &message["result"];
        self.status.clear();
        match request.operation {
            Operation::Complete => {
                if let Some(items) = result.as_array().or_else(|| result["items"].as_array()) {
                    let completion = &mut tab.view.completion;
                    completion.server.clone_from(&request.server);
                    let remaining = 50_usize.saturating_sub(completion.items.len());
                    completion.items.extend(
                        items
                            .iter()
                            .take(remaining)
                            .cloned()
                            .map(completion::Item::Server),
                    );
                    completion.scroll_to_selection = true;
                }
            }
            Operation::References => self.receive_locations(ui::references::Kind::Usages, result),
            Operation::Implementation => {
                self.receive_locations(ui::references::Kind::Implementations, result);
            }
            Operation::Definition => {
                let locations: Vec<_> = language::locations(result).collect();
                if let [location] = locations.as_slice() {
                    self.navigate(location);
                } else {
                    self.usages = locations;
                    self.panels.show(Dock::Usages);
                }
            }
            Operation::CallHierarchy => {
                // Until now the trace shown, and its lookups, belonged to its own server.
                self.trace.start(request.server.clone(), result);
                self.show_tool(tools::Tool::Trace);
            }
            Operation::Rename => self.apply_rename(result),
            Operation::CodeActions => self.code_actions_arrived(result),
            Operation::Format => self.formatted(result),
            Operation::FoldingRange => {}
            Operation::Hover => {
                let parts = documentation::hover_parts(&result["contents"]);
                tab.view.hover = (!parts.is_empty()).then_some(parts);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace;
    use std::{fs, path::PathBuf, time::Duration};

    #[cfg(unix)]
    #[test]
    fn a_crashed_server_drops_its_requests_and_restarts_a_few_times() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let _serial = language::one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        // Its helper keeps the output open, so only the process ending tells.
        let server = temp.path().join("crashing.sh");
        let helpers = temp.path().join("helpers");
        fs::write(
            &server,
            format!(
                "#!/bin/sh\nsleep 1000 &\necho $! >> '{}'\nexit 1\n",
                helpers.display()
            ),
        )?;
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755))?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.custom_lsp = true;
        if let Some(workspace) = &mut editor.workspace {
            workspace.settings.language_servers.insert(
                "rust".into(),
                vec!["/bin/sh".into(), server.display().to_string()],
            );
        }
        editor.open_tab(Path::new("main.rs"));
        let root = dunce::canonicalize(&root)?;
        let main = url::Url::from_file_path(root.join("main.rs")).expect("file url");
        let notes = url::Url::from_file_path(root.join("notes.txt")).expect("file url");
        let manifest = url::Url::from_file_path(root.join("Cargo.toml")).expect("file url");
        let crash = |editor: &mut App| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while editor.clients.contains_key("rust") && std::time::Instant::now() < deadline {
                editor.poll_language_servers(&ctx);
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                !editor.clients.contains_key("rust"),
                "the server did not stop"
            );
        };

        editor.request(Operation::Hover, &ctx, false);
        assert!(editor.clients.contains_key("rust"));
        assert!(editor.queued.is_some());
        // Diagnostics belong to the server that published them, whatever the file.
        let publish = |editor: &mut App, server: &str, uri: &url::Url| {
            editor.server_message(
                server,
                "textDocument/publishDiagnostics",
                &json!({"params": {"uri": uri, "diagnostics": [{"message": server}]}}),
            );
        };
        publish(&mut editor, "rust", &main);
        publish(&mut editor, "rust", &manifest);
        publish(&mut editor, "go", &notes);
        for (id, server) in [(90, "rust"), (91, "go")] {
            editor.requests.push(Request {
                id,
                server: server.into(),
                operation: Operation::Definition,
                path: PathBuf::from("main.rs"),
                place: crate::ui::editor::Place::default(),
                changes: 0,
                cursor: 0,
                sent: Instant::now(),
            });
        }
        crash(&mut editor);
        assert!(editor.queued.is_none());
        assert_eq!(
            editor.requests.iter().map(|r| r.id).collect::<Vec<_>>(),
            [91]
        );
        assert!(editor.diagnostics.for_uri(&main).next().is_none());
        assert!(editor.diagnostics.for_uri(&manifest).next().is_none());
        assert!(editor.diagnostics.for_uri(&notes).next().is_some());
        assert!(editor.status.contains("(1 of 3)"), "{}", editor.status);
        assert!(
            editor.status.contains(".neruvik/logs/lsp-rust.log"),
            "{}",
            editor.status
        );

        for _ in 0..MAX_RESTARTS {
            editor.request(Operation::Hover, &ctx, true);
            assert!(
                editor.clients.contains_key("rust"),
                "a quiet request restarts it"
            );
            crash(&mut editor);
        }
        assert!(editor.failed_servers.contains("rust"));
        assert!(
            editor.status.contains("will not come back"),
            "{}",
            editor.status
        );
        editor.request(Operation::Hover, &ctx, true);
        assert!(!editor.clients.contains_key("rust"));

        editor.request(Operation::Hover, &ctx, false);
        assert!(
            editor.clients.contains_key("rust"),
            "an explicit request still starts it"
        );
        assert!(!editor.server_crashes.contains_key("rust"));
        crash(&mut editor);

        language::stop_all(std::iter::empty());
        let pids = fs::read_to_string(&helpers)?;
        assert_eq!(pids.lines().count(), 5);
        for pid in pids.lines() {
            let pid: libc::pid_t = pid.trim().parse().expect("a pid");
            // SAFETY: signal 0 only checks that the process exists.
            let alive = || unsafe { libc::kill(pid, 0) } == 0;
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while alive() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(!alive(), "helper {pid} outlived its server");
        }
        Ok(())
    }

    /// A call hierarchy shown, and its lookups, stay with their server until the trace
    /// that replaces them arrives from another.
    #[test]
    fn a_new_trace_belongs_to_the_server_that_sent_it() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("main.go"), "package main\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(temp.path(), &ctx);
        editor.open_tab(Path::new("main.go"));
        editor.trace.server = "rust".into();
        let request = Request {
            id: 7,
            server: "go".into(),
            operation: Operation::CallHierarchy,
            path: PathBuf::from("main.go"),
            place: crate::ui::editor::Place::default(),
            changes: 0,
            cursor: 0,
            sent: Instant::now(),
        };
        editor.response(&request, &json!({"id": 7, "result": [{"name": "main"}]}));
        assert_eq!(editor.trace.server, "go");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn implementation_lookup_checks_server_support_before_sending() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = dunce::canonicalize(project.path())?;
        let path = Path::new("main.rs");
        fs::write(root.join(path), "trait Read {}\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.open_tab(path);
        let server = "rust-analyzer";
        let command = ["/bin/sh".into(), "-c".into(), "cat > requests.log".into()];
        let mut client = Client::start(&root, server, &command, ctx.clone())?;
        client.ready = true;
        editor.clients.insert(server.into(), client);

        editor.request(Operation::Implementation, &ctx, false);
        assert!(editor.requests.is_empty());
        assert_ne!(editor.status, "");

        editor
            .clients
            .get_mut(server)
            .expect("test client")
            .capabilities = json!({"implementationProvider": {}});
        editor.request(Operation::Implementation, &ctx, false);
        assert!(editor.requests.iter().any(|request| {
            request.server == server && request.operation == Operation::Implementation
        }));
        let log = root.join("requests.log");
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if fs::read_to_string(&log)
                .is_ok_and(|text| text.contains(r#""method":"textDocument/implementation""#))
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the language server did not receive the implementation request");
    }

    #[cfg(unix)]
    #[test]
    fn a_trace_is_offered_until_the_server_is_known_not_to_support_it() -> io::Result<()> {
        let _serial = language::one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        fs::write(root.join("notes.txt"), "plain text\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.open_tab(Path::new("main.rs"));
        editor.open_tab(Path::new("notes.txt"));
        assert!(editor.can_trace(0), "the first request starts the server");
        assert!(!editor.can_trace(1), "no server knows plain text");

        let command = ["/bin/sh".into(), "-c".into(), "cat > requests.log".into()];
        let key = language::server(Path::new("main.rs"))
            .expect("a Rust server")
            .1[0];
        editor.clients.insert(
            key.into(),
            Client::start(&root, key, &command, ctx.clone())?,
        );
        assert!(editor.can_trace(0), "the server has not answered yet");
        for (capabilities, expected) in [
            (json!({}), false),
            (json!({"callHierarchyProvider": false}), false),
            (json!({"callHierarchyProvider": true}), true),
            (json!({"callHierarchyProvider": {}}), true),
        ] {
            let client = editor.clients.get_mut(key).expect("test client");
            client.ready = true;
            client.capabilities = capabilities;
            assert_eq!(editor.can_trace(0), expected);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_answers_and_stops_in_one_frame_is_not_asked_again() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let _serial = language::one_at_a_time();
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "fn main() {}\n")?;
        let server = temp.path().join("answers-and-stops.sh");
        let reply = r#"{"jsonrpc":"2.0","id":0,"result":{"capabilities":{}}}"#;
        fs::write(
            &server,
            format!(
                "#!/bin/sh\nprintf 'Content-Length: {}\\r\\n\\r\\n%s' '{reply}'\nexit 1\n",
                reply.len()
            ),
        )?;
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755))?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        editor.custom_lsp = true;
        if let Some(workspace) = &mut editor.workspace {
            workspace.settings.language_servers.insert(
                "rust".into(),
                vec!["/bin/sh".into(), server.display().to_string()],
            );
        }
        editor.open_tab(Path::new("main.rs"));

        editor.request(Operation::Hover, &ctx, false);
        assert!(editor.queued.is_some());
        // Hand the poll the reply and the end of the output together, as one frame
        // would see them.
        let client = editor.clients.get_mut("rust").expect("the started server");
        let (sender, messages) = std::sync::mpsc::channel();
        let output = std::mem::replace(&mut client.messages, messages);
        let reply = output
            .recv_timeout(Duration::from_secs(3))
            .expect("the reply to initialize");
        assert_eq!(reply["id"], 0);
        sender.send(reply).expect("an open channel");
        drop(sender);
        editor.poll_language_servers(&ctx);

        assert!(
            !editor.clients.contains_key("rust"),
            "the stopped server was started again"
        );
        assert_eq!(editor.server_crashes.get("rust"), Some(&1));
        assert!(editor.queued.is_none());
        language::stop_all(std::iter::empty());
        Ok(())
    }

    fn wait_for_php(
        editor: &mut App,
        ctx: &Context,
        operation: Operation,
        received: impl Fn(&App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            editor.request(operation, ctx, false);
            let retry = Instant::now() + Duration::from_millis(750);
            while Instant::now() < retry {
                editor.poll(ctx);
                if received(editor) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        panic!("No expected Phpactor result received: {}", editor.status);
    }

    fn counts_the_matches(part: &documentation::Part) -> bool {
        matches!(part, documentation::Part::Markdown(text) if text.contains("Counts the matches."))
    }

    /// Selects the suggestion and waits for the server to resolve its documentation.
    fn expect_documentation(
        editor: &mut App,
        ctx: &Context,
        wanted: impl Fn(&completion::Item) -> bool,
    ) {
        editor.tabs[0].view.completion.index = editor.tabs[0]
            .view
            .completion
            .items
            .iter()
            .position(wanted)
            .expect("a suggestion to document");
        editor.document_selected();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            editor.poll(ctx);
            let documented = editor.tabs[0].view.completion.documented.as_ref();
            if documented.is_some_and(|documented| documented.parts.iter().any(counts_the_matches))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("No documentation received: {}", editor.status);
    }

    const PHP_DECLARATION: &str =
        "<?php\nnamespace Demo;\nclass Search { public function find(): int { return 1; } }\n";

    const PHP_ACTION: &str =
        "<?php\nnamespace Demo;\nfunction run(): int { return (new Search())->find(); }\n";

    fn php_composer_project() -> io::Result<tempfile::TempDir> {
        let temp = tempfile::Builder::new().prefix("neruvik-php-").tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("src"))?;
        fs::write(
            root.join("composer.json"),
            serde_json::to_vec(&json!({
                "name": "neruvik/lsp-test",
                "version": "1.0.0",
                "autoload": {"psr-4": {"Demo\\": "src/"}}
            }))?,
        )?;
        fs::write(root.join("src/Search.php"), PHP_DECLARATION)?;
        fs::write(root.join("src/Action.php"), PHP_ACTION)?;
        let composer = workspace::tool("composer")
            .args(["dump-autoload", "--no-plugins", "--no-scripts"])
            .current_dir(root)
            .output()?;
        assert!(
            composer.status.success(),
            "{}",
            String::from_utf8_lossy(&composer.stderr)
        );
        Ok(temp)
    }

    #[test]
    #[ignore = "requires Phpactor and Composer on PATH"]
    fn phpactor_completes_navigates_and_reports_diagnostics() -> io::Result<()> {
        let _serial = language::one_at_a_time();
        let temp = php_composer_project()?;
        let root = temp.path();
        let search_path = Path::new("src/Search.php");
        let broken_path = Path::new("src/Broken.php");
        fs::write(root.join(broken_path), "<?php\nfunction broken( {\n")?;

        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        // Documented here only, so that the positions the other tests look for stay.
        fs::write(
            root.join(search_path),
            PHP_DECLARATION.replace(
                "public function",
                "/** Counts the matches. */ public function",
            ),
        )?;
        editor.open_project(root, &ctx);
        editor.open_tab(Path::new("src/Action.php"));
        editor.tabs[0].view.cursor = PHP_ACTION.find("find").expect("method name in fixture") + 2;
        let is_find = |item: &completion::Item| item.presentation().0.starts_with("find");
        wait_for_php(&mut editor, &ctx, Operation::Complete, |editor| {
            editor.tabs[0].view.completion.items.iter().any(is_find)
        });
        expect_documentation(&mut editor, &ctx, is_find);
        wait_for_php(&mut editor, &ctx, Operation::Hover, |editor| {
            editor.tabs[0]
                .view
                .hover
                .iter()
                .flatten()
                .any(counts_the_matches)
        });
        wait_for_php(&mut editor, &ctx, Operation::Definition, |editor| {
            editor
                .active
                .map(|index| editor.tabs[index].relative.as_path())
                == Some(search_path)
        });

        editor.open_tab(broken_path);
        let broken_uri = language::uri(&dunce::canonicalize(root)?.join(broken_path))?;
        wait_for_php(&mut editor, &ctx, Operation::Hover, |editor| {
            editor.diagnostics.for_uri(&broken_uri).next().is_some()
        });
        Ok(())
    }

    #[test]
    #[ignore = "requires Phpactor and Composer on PATH"]
    fn php_method_usages_reach_the_editor_and_navigate_to_the_call() -> io::Result<()> {
        let _serial = language::one_at_a_time();
        let temp = php_composer_project()?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(temp.path(), &ctx);
        editor.open_tab(Path::new("src/Search.php"));
        editor.tabs[0].view.cursor = PHP_DECLARATION
            .find("find")
            .expect("method name in fixture")
            + 2;

        wait_for_php(&mut editor, &ctx, Operation::References, |editor| {
            editor
                .references
                .as_ref()
                .is_some_and(|references| !references.is_empty())
        });
        assert!(!editor.panels.shows(Dock::Usages));
        editor.pin_references();
        let location = editor
            .usages
            .iter()
            .find(|location| location.uri.as_str().ends_with("/Action.php"))
            .cloned()
            .unwrap_or_else(|| panic!("{}; {:?}", editor.status, editor.usages));
        assert!(editor.panels.shows(Dock::Usages));
        editor.navigate(&location);
        assert_eq!(
            editor.active.map(|index| &editor.tabs[index].relative),
            Some(&PathBuf::from("src/Action.php"))
        );
        assert!(
            editor.tabs[editor.active.expect("opened tab")]
                .pending_jump
                .is_some()
        );
        Ok(())
    }
}
