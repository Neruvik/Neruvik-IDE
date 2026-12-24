pub(super) mod vsix;

use crate::{App, Document, diagnostics::Diagnostic, language, workspace};
use egui::{Context, Ui};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use url::Url;
use vsix::Extension;

/// How long the host may take to answer `initialize`. Starting Node.js takes a few seconds
/// on a cold or busy machine (antivirus scans, a loaded CI runner), so this is generous: it
/// only has to catch a host that is never going to answer.
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(20);
const PROTOCOL_VERSION: u64 = 1;

#[derive(Default)]
pub(super) struct Extensions {
    installed: Vec<Extension>,
    installing: Option<Receiver<io::Result<Extension>>>,
    host: Option<Host>,
    next_document: u64,
}

struct Host {
    extension_id: String,
    client: language::Client,
    initialized: bool,
    started: Instant,
    log: PathBuf,
    documents: HashMap<PathBuf, OpenDocument>,
    closed: VecDeque<String>,
}

struct OpenDocument {
    id: String,
    revision: u64,
    changes: u64,
    text: String,
    uri: Url,
    collections: BTreeMap<String, Vec<Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Publication {
    document_id: String,
    revision: u64,
    collection_id: String,
    diagnostics: Vec<Value>,
}

impl OpenDocument {
    fn matches(&self, tab: &Document) -> bool {
        self.changes == tab.changes && self.text == tab.text
    }

    fn diagnostics<'a>(&'a self, producer: &'a str) -> impl Iterator<Item = Diagnostic<'a>> {
        self.collections
            .values()
            .flatten()
            .map(|value| Diagnostic::new(value, producer))
    }
}

impl Host {
    fn start(
        project: &Path,
        extension: &Extension,
        installation: Option<tempfile::TempDir>,
        ctx: &Context,
    ) -> io::Result<Self> {
        let project_uri = language::uri(project)?;
        let log = log_path(project, &extension.id);
        let mut command = workspace::tool("node");
        command
            .args([
                "--no-experimental-require-module",
                "-e",
                include_str!("extension_host/host.cjs"),
                "--",
            ])
            .arg(&extension.root)
            .arg(&extension.entry)
            .env_remove("NODE_OPTIONS")
            .current_dir(project);
        let mut client = language::Client::launch(
            &mut command,
            log.clone(),
            language::Protocol::ExtensionHost,
            ctx.clone(),
        )
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(error.kind(), t!("extension.error.node").into_owned())
            } else {
                error
            }
        })?;
        if let Some(directory) = installation {
            client.retain_installation(directory);
        }
        client.send(json!({"id":1,"method":"initialize","params":{
            "protocolVersion":PROTOCOL_VERSION,"projectUri":project_uri
        }}))?;
        Ok(Self {
            extension_id: extension.id.clone(),
            client,
            initialized: false,
            started: Instant::now(),
            log,
            documents: HashMap::new(),
            closed: VecDeque::new(),
        })
    }

    fn synchronize(
        &mut self,
        project: &Path,
        tabs: &[Document],
        next_document: &mut u64,
    ) -> io::Result<()> {
        self.documents.retain(|path, document| {
            let open = tabs.iter().any(|tab| &tab.relative == path);
            if !open {
                self.closed.push_back(document.id.clone());
            }
            open
        });
        while let Some(id) = self.closed.front() {
            self.client
                .send(json!({"method":"textDocument/didClose","params":{"documentId":id}}))?;
            self.closed.pop_front();
        }
        for tab in tabs.iter().filter(|tab| !tab.external() && tab.editable()) {
            let language =
                language::server(&tab.relative).map_or("plaintext", |(language, _)| language);
            self.synchronize_document(project, tab, language, next_document)?;
        }
        Ok(())
    }

    fn synchronize_document(
        &mut self,
        project: &Path,
        tab: &Document,
        language: &str,
        next_document: &mut u64,
    ) -> io::Result<()> {
        if let Some(document) = self.documents.get_mut(&tab.relative) {
            if !document.matches(tab) {
                document.collections.clear();
                let revision = document.revision + 1;
                self.client
                    .send(json!({"method":"textDocument/didChange","params":{
                        "documentId":document.id,"revision":revision,"text":tab.text
                    }}))?;
                document.revision = revision;
                document.changes = tab.changes;
                document.text.clone_from(&tab.text);
            }
        } else {
            let id = (1 + *next_document).to_string();
            let uri = language::uri(&project.join(&tab.relative))?;
            self.client
                .send(json!({"method":"textDocument/didOpen","params":{
                    "documentId":id,"uri":uri,"languageId":language,"revision":1,"text":tab.text
                }}))?;
            *next_document += 1;
            self.documents.insert(
                tab.relative.clone(),
                OpenDocument {
                    id,
                    revision: 1,
                    changes: tab.changes,
                    text: tab.text.clone(),
                    uri,
                    collections: BTreeMap::new(),
                },
            );
        }
        Ok(())
    }

    fn receive(&mut self, tabs: &[Document], ctx: &Context) -> io::Result<()> {
        for _ in 0..256 {
            match self.client.messages.try_recv() {
                Ok(message) => self.message(&message, tabs)?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    return Err(io::Error::other(
                        t!("extension.error.disconnected").into_owned(),
                    ));
                }
            }
        }
        ctx.request_repaint();
        Ok(())
    }

    fn message(&mut self, message: &Value, tabs: &[Document]) -> io::Result<()> {
        if !self.initialized {
            if message["jsonrpc"] == "2.0"
                && message["id"] == 1
                && message.get("error").is_none()
                && message["result"]["protocolVersion"] == PROTOCOL_VERSION
            {
                self.initialized = true;
                return Ok(());
            }
            let error = message["error"]["message"].as_str().map_or_else(
                || t!("extension.error.initialize").into_owned(),
                str::to_owned,
            );
            return Err(io::Error::other(error));
        }
        if message["jsonrpc"] != "2.0" || !message["method"].is_string() {
            eprintln!("Discarded invalid extension host message.");
        } else if let Some(id) = message
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
        {
            self.client
                .send(json!({"id":id,"error":{"code":-32601,"message":"Unknown method"}}))?;
        } else if message.get("id").is_none()
            && message["method"] == "textDocument/publishDiagnostics"
        {
            match Publication::deserialize(&message["params"]) {
                Ok(publication) if !publication.collection_id.is_empty() => {
                    self.publish(publication, tabs);
                }
                _ => eprintln!("Discarded invalid extension diagnostics publication."),
            }
        }
        Ok(())
    }

    fn publish(&mut self, publication: Publication, tabs: &[Document]) {
        let Some((path, document)) = self.documents.iter_mut().find(|(_, document)| {
            document.id == publication.document_id && document.revision == publication.revision
        }) else {
            return;
        };
        if !tabs
            .iter()
            .any(|tab| &tab.relative == path && document.matches(tab))
        {
            return;
        }
        if !publication
            .diagnostics
            .iter()
            .all(|value| valid_diagnostic(value, &document.text))
        {
            eprintln!("Discarded invalid extension diagnostics publication.");
            return;
        }
        if publication.diagnostics.is_empty() {
            document.collections.remove(&publication.collection_id);
        } else {
            document
                .collections
                .insert(publication.collection_id, publication.diagnostics);
        }
    }

    fn poll(
        &mut self,
        project: &Path,
        tabs: &[Document],
        next_document: &mut u64,
        ctx: &Context,
    ) -> io::Result<()> {
        self.receive(tabs, ctx)?;
        if self.client.exited() {
            return Err(io::Error::other(
                t!("extension.error.disconnected").into_owned(),
            ));
        }
        if !self.initialized {
            let left = INITIALIZE_TIMEOUT.saturating_sub(self.started.elapsed());
            if left.is_zero() {
                return Err(io::Error::other(
                    t!("extension.error.initialize").into_owned(),
                ));
            }
            ctx.request_repaint_after(left);
            return Ok(());
        }
        match self.synchronize(project, tabs, next_document) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                ctx.request_repaint_after(Duration::from_millis(16));
                Ok(())
            }
            result => result,
        }
    }
}

fn valid_diagnostic(value: &Value, text: &str) -> bool {
    let Ok(range) = language::Range::deserialize(&value["range"]) else {
        return false;
    };
    (range.start.line, range.start.character) <= (range.end.line, range.end.character)
        && valid_position(text, range.start)
        && valid_position(text, range.end)
        && value["message"].is_string()
        && matches!(value["severity"].as_u64(), Some(1..=4))
        && value.get("source").is_none_or(Value::is_string)
        && value.get("code").is_none_or(|code| {
            code.is_string()
                || code
                    .as_i64()
                    .is_some_and(|number| number.unsigned_abs() <= 9_007_199_254_740_991)
        })
}

fn valid_position(text: &str, position: language::Position) -> bool {
    text.split('\n').nth(position.line).is_some_and(|line| {
        let mut column = 0;
        for character in line.chars() {
            if column >= position.character {
                break;
            }
            column += character.len_utf16();
        }
        column == position.character
    })
}

fn log_path(project: &Path, id: &str) -> PathBuf {
    project
        .join(neruvik::DATA_DIR)
        .join("logs")
        .join(format!("extension-{id}.log"))
}

impl Extensions {
    fn open_document(&self, tab: &Document) -> Option<(&Host, &OpenDocument)> {
        let host = self.host.as_ref()?;
        let document = host.documents.get(&tab.relative)?;
        document.matches(tab).then_some((host, document))
    }

    pub fn for_tab(&self, tab: &Document) -> impl Iterator<Item = Diagnostic<'_>> {
        self.open_document(tab)
            .into_iter()
            .flat_map(|(host, doc)| doc.diagnostics(&host.extension_id))
    }

    pub fn diagnostics<'a>(
        &'a self,
        tabs: &'a [Document],
    ) -> impl Iterator<Item = (&'a Url, Diagnostic<'a>)> {
        tabs.iter()
            .filter_map(|tab| self.open_document(tab))
            .flat_map(|(host, doc)| {
                doc.diagnostics(&host.extension_id)
                    .map(|diagnostic| (&doc.uri, diagnostic))
            })
    }

    pub fn active(&self) -> bool {
        self.host.is_some()
    }

    pub fn load(project: &Path) -> Self {
        Self {
            installed: vsix::installed(project),
            ..Self::default()
        }
    }

    pub fn close(&mut self, path: &Path) {
        if let Some(host) = &mut self.host
            && let Some(document) = host.documents.remove(path)
        {
            host.closed.push_back(document.id);
        }
    }

    pub fn stop(&mut self) {
        self.host = None;
    }

    pub fn activate(
        &mut self,
        project: &Path,
        extension: &Extension,
        installation: Option<tempfile::TempDir>,
        ctx: &Context,
    ) -> Result<(), String> {
        self.stop();
        self.host = Some(
            Host::start(project, extension, installation, ctx).map_err(|error| {
                host_error(&extension.id, &error, &log_path(project, &extension.id))
            })?,
        );
        Ok(())
    }

    fn install(&mut self, project: &Path, ctx: &Context) {
        let Some(package) = rfd::FileDialog::new()
            .add_filter("VSIX", &["vsix"])
            .pick_file()
        else {
            return;
        };
        let project = project.to_owned();
        let ctx = ctx.clone();
        let (sender, receiver) = mpsc::channel();
        self.installing = Some(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(vsix::install(&project, &package));
            ctx.request_repaint();
        });
    }

    fn poll_installation(&mut self) -> Option<String> {
        let result = match self.installing.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other(t!("extension.error.package").into_owned()))
            }
        };
        self.installing = None;
        Some(match result {
            Ok(extension) => {
                let message = t!("extension.status.installed", name = extension.name).into_owned();
                self.installed.push(extension);
                self.installed
                    .sort_by(|first, second| first.id.cmp(&second.id));
                message
            }
            Err(error) => t!("extension.error.install", error = error).into_owned(),
        })
    }
}

fn host_error(id: &str, error: &io::Error, log: &Path) -> String {
    t!(
        "extension.error.host",
        name = id,
        error = error,
        log = log.display()
    )
    .into_owned()
}

impl App {
    pub(super) fn poll_extensions(&mut self, ctx: &Context) {
        let Some(project) = self.workspace.as_ref().map(crate::Workspace::root) else {
            return;
        };
        if let Some(message) = self.extensions.poll_installation() {
            self.status = message;
        }
        if let Some(host) = &mut self.extensions.host
            && let Err(error) =
                host.poll(project, &self.tabs, &mut self.extensions.next_document, ctx)
        {
            self.status = host_error(&host.extension_id, &error, &host.log);
            #[cfg(feature = "marketplace")]
            self.marketplace.report_vsix_failure(&self.status);
            self.extensions.stop();
        }
    }

    pub(super) fn extension_panel(&mut self, ui: &mut Ui) {
        let Some(project) = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root().to_owned())
        else {
            return;
        };
        ui.separator();
        ui.strong(t!("extension.heading"));
        if ui
            .add_enabled(
                self.extensions.installing.is_none(),
                egui::Button::new(t!("extension.install")),
            )
            .clicked()
        {
            self.extensions.install(&project, ui.ctx());
        }
        if self.extensions.installing.is_some() {
            ui.spinner();
        }
        if !self.extensions.installed.is_empty() {
            ui.label(t!("extension.trust"));
        }
        let mut toggled = None;
        for (index, extension) in self.extensions.installed.iter().enumerate() {
            let mut active = self
                .extensions
                .host
                .as_ref()
                .is_some_and(|host| host.extension_id == extension.id);
            if ui
                .checkbox(&mut active, &extension.name)
                .on_hover_text(&extension.id)
                .changed()
            {
                toggled = Some((index, active));
            }
        }
        if let Some((index, active)) = toggled {
            #[cfg(feature = "marketplace")]
            self.stop_marketplace_vsix();
            if active {
                let extension = self.extensions.installed[index].clone();
                if let Err(message) = self
                    .extensions
                    .activate(&project, &extension, None, ui.ctx())
                {
                    self.status = message;
                }
            } else {
                self.extensions.stop();
            }
            ui.ctx().request_repaint();
        }
        if self
            .extensions
            .host
            .as_ref()
            .is_some_and(|host| !host.initialized)
        {
            ui.spinner();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread};

    const FIXTURE: &str = r"
const vscode = require('vscode');
exports.activate = ({subscriptions}) => {
    if (!vscode.workspace.textDocuments.some(doc => doc.languageId === 'plaintext' && doc.getText() === 'notes')) {
        throw Error('missing open plain-text buffer');
    }
    const first = vscode.languages.createDiagnosticCollection('first');
    const second = vscode.languages.createDiagnosticCollection('second');
    function lint(doc) {
        if (doc.getText() === 'crash') process.exit(1);
        const range = new vscode.Range(0, 0, 0, 1);
        first.set(doc.uri, [new vscode.Diagnostic(range, 'first result')]);
        second.set(doc.uri, [new vscode.Diagnostic(range, 'second result')]);
    }
    subscriptions.push(first, second, vscode.workspace.onDidOpenTextDocument(lint),
        vscode.workspace.onDidChangeTextDocument(event => lint(event.document)));
};
";

    /// What the host wrote to its log, so that a failure on a CI runner can be read.
    fn host_log(app: &App) -> String {
        app.extensions
            .host
            .as_ref()
            .and_then(|host| fs::read_to_string(&host.log).ok())
            .unwrap_or_else(|| "(no host log)".into())
    }

    fn wait_for(app: &mut App, ctx: &Context, condition: impl Fn(&App) -> bool) {
        // Longer than `INITIALIZE_TIMEOUT`, so that a host that never answers fails with
        // its own message rather than with this one.
        let until = Instant::now() + INITIALIZE_TIMEOUT + Duration::from_secs(10);
        while !condition(app) {
            assert!(
                Instant::now() < until,
                "waiting for extension host: {}\nhost log:\n{}",
                app.status,
                host_log(app)
            );
            app.poll_extensions(ctx);
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn inject_clear(app: &mut App, id: &str, revision: u64, collection: &str) -> io::Result<()> {
        let host = app
            .extensions
            .host
            .as_mut()
            .ok_or_else(|| io::Error::other("host missing"))?;
        host.publish(
            Publication {
                document_id: id.into(),
                revision,
                collection_id: collection.into(),
                diagnostics: Vec::new(),
            },
            &app.tabs,
        );
        Ok(())
    }

    fn document_id(app: &App, path: &Path) -> io::Result<String> {
        app.extensions
            .host
            .as_ref()
            .and_then(|host| host.documents.get(path))
            .map(|document| document.id.clone())
            .ok_or_else(|| io::Error::other("synchronized document missing"))
    }

    #[test]
    fn host_collections_and_lsp_coexist_through_edits_reopen_and_disconnect() -> io::Result<()> {
        if workspace::locate("node").is_none() {
            return Ok(());
        }
        let _host_test = language::one_at_a_time();
        let project = tempfile::tempdir()?;
        let root = dunce::canonicalize(project.path())?;
        let source = Path::new("index.js");
        let entry = root.join("fixture.cjs");
        fs::write(root.join(source), "one")?;
        let notes = Path::new("notes.txt");
        fs::write(root.join(notes), "notes")?;
        fs::write(&entry, FIXTURE)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.open_project(&root, &ctx);
        app.open_tab(notes);
        app.open_tab(source);
        let index = app
            .active
            .ok_or_else(|| io::Error::other("JavaScript tab missing"))?;
        let extension = Extension {
            id: "example.lint".into(),
            name: "Fixture".into(),
            root: root.clone(),
            entry,
            #[cfg(feature = "marketplace")]
            version: None,
        };
        app.extensions
            .activate(&root, &extension, None, &ctx)
            .map_err(io::Error::other)?;
        let uri = language::uri(&root.join(source))?;
        app.server_message(
            "language-server",
            "textDocument/publishDiagnostics",
            &json!({
                "params": {"uri": uri, "diagnostics": [{
                    "message":"server result", "source":"LSP", "severity":2,
                    "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}
                }]}
            }),
        );
        wait_for(&mut app, &ctx, |app| app.diagnostic_entries().count() == 3);
        assert_eq!(app.problem_counts(), (2, 1));
        assert!(
            app.diagnostic_entries()
                .all(|(document_uri, _)| *document_uri == uri)
        );
        let labels: Vec<_> = app
            .diagnostic_entries()
            .map(|(_, item)| item.label())
            .collect();
        assert_eq!(
            labels,
            [
                "LSP · server result",
                "example.lint · first result",
                "example.lint · second result"
            ]
        );
        assert_eq!(app.diagnostics.for_server(&uri, "language-server").len(), 1);
        let id = document_id(&app, source)?;

        inject_clear(&mut app, &id, 1, "collection-1")?;
        assert_eq!(app.problem_counts(), (1, 1));
        app.tabs[index].text = "new text".into();
        app.tabs[index].changes += 1;
        assert_eq!(app.problem_counts(), (0, 1));
        wait_for(&mut app, &ctx, |app| app.problem_counts() == (2, 1));
        inject_clear(&mut app, &id, 1, "collection-2")?;
        assert_eq!(app.problem_counts(), (2, 1));

        app.tabs[index].text = "one".into();
        app.close_tab(index);
        assert_eq!(app.problem_counts(), (0, 1));
        app.open_tab(source);
        wait_for(&mut app, &ctx, |app| app.problem_counts() == (2, 1));
        assert_ne!(document_id(&app, source)?, id);
        inject_clear(&mut app, &id, 1, "collection-2")?;
        assert_eq!(app.problem_counts(), (2, 1));

        app.tabs[index].text = "crash".into();
        app.tabs[index].changes += 1;
        wait_for(&mut app, &ctx, |app| !app.extensions.active());
        assert_eq!(app.problem_counts(), (0, 1));
        assert!(
            app.status.contains("extension-example.lint.log"),
            "{}",
            app.status
        );
        language::stop_all(std::iter::empty());
        Ok(())
    }

    #[cfg(feature = "marketplace")]
    #[test]
    fn staged_vsix_can_read_its_files_during_deactivation() -> io::Result<()> {
        use std::io::{Seek, Write};
        use zip::{ZipWriter, write::SimpleFileOptions};

        if workspace::locate("node").is_none() {
            return Ok(());
        }
        let _host_test = language::one_at_a_time();
        let project = tempfile::tempdir()?;
        let root = dunce::canonicalize(project.path())?;
        fs::write(root.join("index.js"), "one")?;
        fs::write(root.join("notes.txt"), "notes")?;
        let mut archive = ZipWriter::new(tempfile::tempfile()?);
        let options = SimpleFileOptions::default();
        archive.start_file("extension/package.json", options)?;
        archive.write_all(
            br#"{
            "publisher":"example","name":"lint","version":"1.0.0",
            "main":"index.cjs","activationEvents":["onLanguage:javascript"]
        }"#,
        )?;
        archive.start_file("extension/index.cjs", options)?;
        archive.write_all(FIXTURE.as_bytes())?;
        archive.write_all(
            br"
exports.deactivate = () => {
    const fs = require('node:fs');
    fs.writeFileSync('deactivated', fs.readFileSync(__filename).length > 0 ? 'yes' : 'no');
};
",
        )?;
        let mut archive = archive.finish()?;
        archive.rewind()?;
        let installation = tempfile::tempdir()?;
        let staged = installation.path().to_path_buf();
        let extension = vsix::stage_marketplace(archive, &staged, "example.lint", "1.0.0")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.open_project(&root, &ctx);
        app.open_tab(Path::new("notes.txt"));
        app.open_tab(Path::new("index.js"));
        app.extensions
            .activate(&root, &extension, Some(installation), &ctx)
            .map_err(io::Error::other)?;
        wait_for(&mut app, &ctx, |app| app.problem_counts() == (2, 0));
        app.extensions.stop();
        assert_eq!(app.problem_counts(), (0, 0));
        language::stop_all(std::iter::empty());
        assert_eq!(fs::read_to_string(root.join("deactivated"))?, "yes");
        assert!(!staged.exists());
        Ok(())
    }
}
