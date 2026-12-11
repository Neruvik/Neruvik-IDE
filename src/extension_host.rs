mod vsix;

use crate::{language, workspace, App, Document};
use egui::{Context, Ui};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use vsix::Extension;

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(5);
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
    text: String,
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

impl Host {
    fn start(project: &Path, extension: &Extension, ctx: &Context) -> io::Result<Self> {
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
        for tab in tabs.iter().filter(|tab| !tab.external()) {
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
            if document.text != tab.text {
                document.collections.clear();
                let revision = document.revision + 1;
                self.client
                    .send(json!({"method":"textDocument/didChange","params":{
                        "documentId":document.id,"revision":revision,"text":tab.text
                    }}))?;
                document.revision = revision;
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
                    text: tab.text.clone(),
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
            .any(|tab| &tab.relative == path && tab.text == document.text)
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
        if let Some(host) = &mut self.host {
            if let Some(document) = host.documents.remove(path) {
                host.closed.push_back(document.id);
            }
        }
    }

    pub fn stop(&mut self) {
        self.host = None;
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

impl App {
    pub(super) fn poll_extensions(&mut self, ctx: &Context) {
        let Some(project) = self.workspace.as_ref().map(crate::Workspace::root) else {
            return;
        };
        if let Some(message) = self.extensions.poll_installation() {
            self.status = message;
        }
        if let Some(host) = &mut self.extensions.host {
            if let Err(error) =
                host.poll(project, &self.tabs, &mut self.extensions.next_document, ctx)
            {
                self.status = t!(
                    "extension.error.host",
                    name = host.extension_id,
                    error = error,
                    log = host.log.display()
                )
                .into_owned();
                self.extensions.stop();
            }
        }
    }

    pub(super) fn extension_panel(&mut self, ui: &mut Ui) {
        let Some(project) = self.workspace.as_ref().map(crate::Workspace::root) else {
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
            self.extensions.install(project, ui.ctx());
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
            self.extensions.stop();
            if active {
                let extension = &self.extensions.installed[index];
                match Host::start(project, extension, ui.ctx()) {
                    Ok(host) => self.extensions.host = Some(host),
                    Err(error) => {
                        self.status = t!(
                            "extension.error.host",
                            name = extension.id,
                            error = error,
                            log = log_path(project, &extension.id).display()
                        )
                        .into_owned();
                    }
                }
            }
            ui.ctx().request_repaint();
        }
        if let Some(host) = &self.extensions.host {
            if host.initialized {
                let count = host
                    .documents
                    .values()
                    .flat_map(|document| document.collections.values())
                    .map(Vec::len)
                    .sum::<usize>();
                ui.label(t!("extension.status.diagnostics", count = count));
            } else {
                ui.spinner();
            }
        }
    }
}
