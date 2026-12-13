use super::{
    Captured, Choice, Environment, Request, Response, Scope, Source, SuggestionKind, Summary,
    Transport, Value, cookies, har, ignore, is_http_file, oauth,
    pipeline::{self, Effects, Session},
    plan, request_at, runner, save_body, script, secrets, send_with, summaries,
};
use crate::{
    App, Color32, Context, Dock, Document, Frame, PathBuf, Receiver, RichText, TryRecvError, Ui,
    completion::Local,
    fs,
    gutter::GutterMark,
    language, pal,
    problems::{Fix, Problem, Report},
};
use neruvik::DATA_DIR;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// The grammar that colors `.http` files, offered to the editor's highlighter.
pub static GRAMMAR: crate::grammars::Grammar =
    crate::grammars::Grammar::embedding(&["http", "rest"], include_str!("http.sublime-syntax"));

const DIR: &str = "http";

/// The service name of the secrets in the system's credential store.
const SERVICE: &str = "neruvik-http";

/// How long the environment files read for a file stay valid while the file is open.
const RELOAD: Duration = Duration::from_millis(1500);

/// The starter `.http` file; only the request names are translated.
fn sample() -> String {
    format!(
        "@host = https://httpbin.org

### {}
GET {{{{host}}}}/get?neruvik=1
Accept: application/json

### {}
POST {{{{host}}}}/post
Content-Type: application/json

{{\"hello\": \"neruvik\"}}
",
        t!("http.sample.get"),
        t!("http.sample.post")
    )
}

/// What sending one request gave.
pub(super) struct Outcome {
    pub(super) result: Result<String, String>,
    pub(super) captured: Vec<(String, String)>,
    pub(super) notes: Vec<String>,
    pub(super) meta: runner::Meta,
    pub(super) effects: Effects,
    /// The request was never sent: a script failed or a variable is missing.
    pub(super) refused: bool,
    /// The file of the history that holds the exchange.
    pub(super) history: Option<PathBuf>,
}

/// What a finished request hands back to the application.
pub struct Finished {
    pub(super) name: String,
    pub(super) result: Result<String, String>,
    /// The values `# @capture` took from the response.
    pub(super) captured: Vec<(String, String)>,
    /// What happened besides the response: captures, the saved body, the history entry.
    pub(super) notes: Vec<String>,
    pub(super) meta: runner::Meta,
    /// The scripts that ran for the request, and what they did to `client.global`.
    pub(super) effects: Effects,
    /// The request was never sent: a script failed or a variable is missing. The run goes on.
    pub(super) refused: bool,
    /// The file of the history that holds the exchange.
    pub(super) history: Option<PathBuf>,
}

/// What the application keeps for OAuth tokens.
pub(super) struct Tokens {
    pub(super) store: Arc<dyn oauth::Store>,
    /// Opens the browser; replaced in tests, which have none.
    pub(super) browser: Option<oauth::Browser>,
    /// A button's work in progress: the name of its entry, and the answer when it is done.
    pub(super) job: Option<(String, Receiver<oauth::Used>)>,
    /// What is known about the tokens of the entries, read again now and then.
    pub(super) status: RefCell<Option<TokenStatus>>,
}

impl Default for Tokens {
    fn default() -> Self {
        Self {
            store: Arc::new(oauth::Keyring::default()),
            browser: None,
            job: None,
            status: RefCell::new(None),
        }
    }
}

/// The tokens of the entries of one environment, as read at one moment.
pub(super) struct TokenStatus {
    pub(super) at: Instant,
    pub(super) key: (PathBuf, Option<String>),
    pub(super) rows: Vec<TokenRow>,
}

/// One entry in the list of tokens.
#[derive(Clone)]
pub(super) struct TokenRow {
    pub(super) name: String,
    pub(super) token: Option<oauth::Token>,
    /// Why the entry cannot be used, when it cannot.
    pub(super) problem: Option<String>,
}

/// The secrets of one environment, or why they could not be read.
struct Stored {
    environment: Option<String>,
    values: BTreeMap<String, Value>,
    error: Option<String>,
}

/// The environment files read for one file and one choice.
pub(super) struct Loaded {
    key: (PathBuf, Option<String>),
    at: Instant,
    pub(super) environment: Environment,
    /// Files with private values that Git does not ignore.
    unignored: Vec<PathBuf>,
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of what the panel is waiting for"
)]
pub struct Panel {
    pub job: Option<Receiver<Finished>>,
    pub result: String,
    /// The scripts that ran for the response shown, with their output.
    pub scripts: Vec<script::Run>,
    /// The tokens the request of the response shown used.
    pub(super) auth: Vec<oauth::Used>,
    /// Where tokens are kept, how a browser is opened, and the button that is working.
    pub(super) tokens: Tokens,
    /// The history file of the response shown, relative to the project.
    pub(super) history_file: Option<PathBuf>,
    /// The tab of the response view that is open.
    pub(crate) tab: super::tabs::Tab,
    /// The lines shown under the response: what was captured, saved and kept.
    pub notes: Vec<String>,
    pub collection: Option<Vec<(PathBuf, Vec<Summary>)>>,
    /// The requests of a run, and what came of them so far.
    pub(super) batch: Option<runner::Batch>,
    /// The history tab, while it is open.
    pub(crate) history: Option<super::history_view::View>,
    /// The two exchanges the comparison tab shows.
    pub(crate) compare: Option<super::history::Comparison>,
    /// The cookie jar of the project, read from its file when first needed.
    pub(super) jar: RefCell<Option<Arc<cookies::Jar>>>,
    /// Values taken from responses in this session; they are never written to disk.
    pub captured: Captured,
    /// The environment picked above each `.http` file.
    pub choices: BTreeMap<PathBuf, Choice>,
    /// The line of a request that waits for the environment to run in.
    asking: Option<usize>,
    /// Whether `Run all` waits for the environment to run in.
    pub(super) asking_all: bool,
    /// The proxy password typed in Settings, until it is saved to the credential store.
    pub(super) proxy_password: String,
    /// Whether the person was asked to add the private files to `.gitignore`.
    confirm_ignore: bool,
    /// Open the list of environments on the next frame.
    open_picker: bool,
    /// Whether private values are shown in the variables list.
    reveal: bool,
    /// The form that adds a secret: its name and value.
    secret_draft: (String, String),
    pub(super) loaded: RefCell<Option<Rc<Loaded>>>,
    /// The secrets read from the credential store for one environment, until they change.
    secrets: RefCell<Option<Stored>>,
}

impl Panel {
    /// Whether the response has tabs: it does when a script ran for it or a token was used.
    pub(super) fn has_tabs(&self) -> bool {
        !self.scripts.is_empty() || !self.auth.is_empty()
    }

    pub fn choice(&self, relative: &std::path::Path) -> Choice {
        self.choices.get(relative).cloned().unwrap_or_default()
    }
}

impl App {
    fn http_collection(&mut self) {
        if self.http.collection.is_some() {
            return;
        }
        let Some(workspace) = &self.workspace else {
            return;
        };
        let root = workspace.root();
        let mut paths: Vec<PathBuf> = workspace
            .files
            .iter()
            .filter(|path| is_http_file(path))
            .cloned()
            .collect();
        for entry in fs::read_dir(root.join(DATA_DIR).join(DIR))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if is_http_file(&path)
                && let Ok(relative) = path.strip_prefix(root)
                && !paths.iter().any(|known| known == relative)
            {
                paths.push(relative.to_path_buf());
            }
        }
        paths.sort();
        let collection = paths
            .into_iter()
            .filter_map(|path| {
                let text = self
                    .tabs
                    .iter()
                    .find(|tab| tab.relative == path)
                    .map(|tab| tab.text.clone())
                    .or_else(|| fs::read_to_string(root.join(&path)).ok())?;
                Some((path, summaries(&text)))
            })
            .collect();
        self.http.collection = Some(collection);
    }

    /// Turns a cURL command pasted into a `.http` file into a request, keeping the command
    /// above it as a comment.
    pub(crate) fn convert_pasted_curl(&mut self, ctx: &Context, index: usize) {
        if !is_http_file(&self.tabs[index].relative) {
            return;
        }
        let mut failed = None;
        ctx.input_mut(|input| {
            for event in &mut input.events {
                if let egui::Event::Paste(text) = event
                    && super::curl::looks_like_curl(text)
                {
                    match super::curl::to_http(text) {
                        Ok(converted) => *text = converted,
                        Err(error) => failed = Some(error),
                    }
                }
            }
        });
        if let Some(error) = failed {
            self.status = error;
        }
    }

    /// Copies the request under the caret as a cURL command.
    pub(crate) fn copy_http_as_curl(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        let choice = self.http.choice(&tab.relative);
        let line = tab.cursor_position().line;
        self.status = match self.http_request(tab, line, choice.name()) {
            Ok((_, request)) => {
                ctx.copy_text(super::curl::from_request(&request));
                t!("http.curl.copied").into_owned()
            }
            Err(error) => error,
        };
    }

    /// Converts a Postman collection file into a `.http` file and opens it.
    pub(crate) fn import_postman_collection(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Postman collection", &["json"])
            .pick_file()
        else {
            return;
        };
        self.status = match self.import_postman_file(&path) {
            Ok(message) => message,
            Err(error) => error,
        };
    }

    /// Writes the `.http` file for the collection at `path`: next to it when it is inside the
    /// project, otherwise in the project's data folder. Returns what to tell the person.
    pub(crate) fn import_postman_file(&mut self, path: &std::path::Path) -> Result<String, String> {
        let root = self
            .workspace
            .as_ref()
            .map(|w| w.root().to_path_buf())
            .ok_or_else(|| t!("http.error.no_result").into_owned())?;
        let json = fs::read_to_string(path)
            .map_err(|e| t!("http.postman.read", path = path.display(), error = e).into_owned())?;
        let converted = super::postman::convert(&json)?;
        let stem: String = converted
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let directory = path
            .parent()
            .filter(|folder| folder.starts_with(&root))
            .map_or_else(|| root.join(DATA_DIR).join(DIR), PathBuf::from);
        let mut target = directory.join(format!("{stem}.http"));
        for n in 2.. {
            if !target.exists() {
                break;
            }
            target = directory.join(format!("{stem}-{n}.http"));
        }
        fs::create_dir_all(&directory)
            .and_then(|()| fs::write(&target, &converted.text))
            .map_err(|e| t!("http.error.file", error = e).into_owned())?;
        self.http.collection = None;
        let relative = target.strip_prefix(&root).unwrap_or(&target).to_path_buf();
        self.open_tab(&relative);
        Ok(t!(
            "http.postman.done",
            count = converted.requests,
            path = relative.display()
        )
        .into_owned())
    }

    /// Sends the request under the caret of the active `.http` tab.
    pub(crate) fn execute_http_tab(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if is_http_file(&tab.relative) {
            let line = tab.cursor_position().line;
            self.execute_http_at(line, ctx);
        }
    }

    /// Sends the request at `line` of the active `.http` tab, and shows its response in
    /// the dock. The gutter's play button calls this with its own line.
    pub(crate) fn execute_http_at(&mut self, line: usize, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if !is_http_file(&tab.relative) || self.http.job.is_some() {
            return;
        }
        match self.http.choice(&tab.relative) {
            Choice::Ask => self.http.asking = Some(line),
            choice => self.start_http(line, choice.name(), ctx),
        }
    }

    /// The environment files for `tab`, read again when they are older than [`RELOAD`].
    fn http_environment(&self, tab: &Document, selected: Option<&str>) -> Rc<Loaded> {
        self.http_environment_at(&tab.relative, selected)
    }

    /// The environment files for the `.http` file `relative`.
    pub(super) fn http_environment_at(
        &self,
        relative: &std::path::Path,
        selected: Option<&str>,
    ) -> Rc<Loaded> {
        let key = (relative.to_path_buf(), selected.map(str::to_owned));
        if let Some(loaded) = self
            .http
            .loaded
            .borrow()
            .as_ref()
            .filter(|loaded| loaded.key == key && loaded.at.elapsed() < RELOAD)
        {
            return Rc::clone(loaded);
        }
        let mut loaded = Loaded {
            key,
            at: Instant::now(),
            environment: Environment::default(),
            unignored: Vec::new(),
        };
        if let Some(root) = self.workspace.as_ref().map(crate::Workspace::root) {
            let directory = root.join(relative);
            let directory = directory.parent().unwrap_or(root);
            loaded.environment = Environment::load(directory, root, selected, &self.variables());
            loaded.unignored = ignore::unignored(root, &loaded.environment.keep_private);
            let (values, error) = self.http_secrets(root, selected);
            loaded.environment.secret = values;
            loaded
                .environment
                .problems
                .extend(error.map(|title| super::env::Problem {
                    file: PathBuf::new(),
                    line: None,
                    title,
                    detail: String::new(),
                }));
        }
        let loaded = Rc::new(loaded);
        *self.http.loaded.borrow_mut() = Some(Rc::clone(&loaded));
        loaded
    }

    /// The secrets of `selected` from the credential store. They are read once and kept
    /// until one is added or removed, so that drawing a frame never asks the store.
    fn http_secrets(
        &self,
        root: &std::path::Path,
        selected: Option<&str>,
    ) -> (BTreeMap<String, Value>, Option<String>) {
        if let Some(stored) = self
            .http
            .secrets
            .borrow()
            .as_ref()
            .filter(|stored| stored.environment.as_deref() == selected)
        {
            return (stored.values.clone(), stored.error.clone());
        }
        let folder = root.join(DATA_DIR).join(DIR);
        let mut stored = Stored {
            environment: selected.map(str::to_owned),
            values: BTreeMap::new(),
            error: None,
        };
        for name in secrets::names(&folder, selected) {
            let read = crate::credentials::entry(SERVICE, &secret_account(root, selected, &name))
                .and_then(|entry| entry.get_password().map_err(|e| e.to_string()));
            match read {
                Ok(text) => {
                    stored.values.insert(
                        name,
                        Value {
                            text,
                            source: Source::Secret,
                        },
                    );
                }
                Err(error) => {
                    stored.error = Some(t!("http.secret.failed", error = error).into_owned());
                }
            }
        }
        let found = (stored.values.clone(), stored.error.clone());
        *self.http.secrets.borrow_mut() = Some(stored);
        found
    }

    /// Stores `value` in the credential store as the secret `name` of `environment`.
    pub(crate) fn save_http_secret(
        &mut self,
        environment: Option<&str>,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !valid {
            return Err(t!("http.secret.bad_name").into_owned());
        }
        if value.len() < 4 {
            return Err(t!("http.secret.short").into_owned());
        }
        let root = self
            .workspace
            .as_ref()
            .map(|w| w.root().to_path_buf())
            .ok_or_else(|| t!("http.error.no_result").into_owned())?;
        let failed = |error: String| t!("http.secret.failed", error = error).into_owned();
        crate::credentials::entry(SERVICE, &secret_account(&root, environment, name))
            .and_then(|entry| entry.set_password(value).map_err(|e| e.to_string()))
            .map_err(failed)?;
        secrets::add(&root.join(DATA_DIR).join(DIR), environment, name)
            .map_err(|e| failed(e.to_string()))?;
        *self.http.secrets.borrow_mut() = None;
        *self.http.loaded.borrow_mut() = None;
        Ok(())
    }

    /// Removes the secret `name` of `environment` from the credential store.
    pub(crate) fn forget_http_secret(
        &mut self,
        environment: Option<&str>,
        name: &str,
    ) -> Result<(), String> {
        let root = self
            .workspace
            .as_ref()
            .map(|w| w.root().to_path_buf())
            .ok_or_else(|| t!("http.error.no_result").into_owned())?;
        let failed = |error: String| t!("http.secret.failed", error = error).into_owned();
        if let Ok(entry) =
            crate::credentials::entry(SERVICE, &secret_account(&root, environment, name))
        {
            // A value that is already gone is what was asked for.
            let _ = entry.delete_credential();
        }
        secrets::remove(&root.join(DATA_DIR).join(DIR), environment, name)
            .map_err(|e| failed(e.to_string()))?;
        *self.http.secrets.borrow_mut() = None;
        *self.http.loaded.borrow_mut() = None;
        Ok(())
    }

    /// The request at `line` of `tab`, with the variables of the environment `selected`
    /// filled in. The files are read again, so a value saved a moment ago counts.
    pub(crate) fn http_request(
        &self,
        tab: &Document,
        line: usize,
        selected: Option<&str>,
    ) -> Result<(String, Request), String> {
        self.http_request_in(&tab.relative, &tab.text, line, selected, BTreeMap::new())
    }

    /// The request at `line` of the `.http` file `relative`, whose text is `text`.
    /// `overrides` are variables of a `run` line or of one pass of `# @foreach`.
    pub(super) fn http_request_in(
        &self,
        relative: &std::path::Path,
        text: &str,
        line: usize,
        selected: Option<&str>,
        overrides: BTreeMap<String, String>,
    ) -> Result<(String, Request), String> {
        *self.http.loaded.borrow_mut() = None;
        let loaded = self.http_environment_at(relative, selected);
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
        let directory = root
            .as_ref()
            .and_then(|root| root.join(relative).parent().map(PathBuf::from));
        let scope =
            Scope::new(text, &self.http.captured, &loaded.environment).with_overrides(overrides);
        let (name, mut request) = request_at(text, line, &scope, &directory.unwrap_or_default())?;
        request.origin = super::Origin {
            file: relative.display().to_string(),
            line,
            name: name.clone(),
            environment: selected.map(str::to_owned),
        };
        Ok((name, request))
    }

    /// The tools of an OAuth flow: where tokens are kept and how a browser is opened.
    pub(super) fn http_auth_kit(&self, selected: Option<&str>, ctx: &Context) -> oauth::Kit {
        let root = self
            .workspace
            .as_ref()
            .map_or_default(|workspace| workspace.root().display().to_string());
        let ctx = ctx.clone();
        let browser = self.http.tokens.browser.clone().unwrap_or_else(|| {
            Arc::new(move |url: &str| {
                ctx.open_url(egui::OpenUrl::new_tab(url));
                ctx.request_repaint();
            })
        });
        oauth::Kit {
            store: Arc::clone(&self.http.tokens.store),
            browser,
            scope: format!("{root}|{}", selected.unwrap_or_default()),
            wait: Duration::from_secs(300),
        }
    }

    /// Takes what a finished request handed back: the captured values, the notes and the
    /// response (or error) the dock shows.
    pub(crate) fn poll_http(&mut self, ctx: &Context) {
        self.poll_token_job();
        let Some(received) = self.http.job.as_ref().map(Receiver::try_recv) else {
            return;
        };
        let finished = match received {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Finished {
                name: String::new(),
                result: Err(t!("http.error.no_result").into_owned()),
                captured: Vec::new(),
                notes: Vec::new(),
                meta: runner::Meta::default(),
                effects: Effects::default(),
                refused: false,
                history: None,
            },
        };
        self.http.job = None;
        self.http.history_file.clone_from(&finished.history);
        let changes = &finished.effects.globals;
        if changes.cleared_all {
            self.http.captured.clear();
        }
        for name in &changes.cleared {
            self.http.captured.remove(name);
        }
        self.http.scripts.clone_from(&finished.effects.runs);
        self.http.auth.clone_from(&finished.effects.auth);
        *self.http.tokens.status.borrow_mut() = None;
        self.http.tab = super::script_view::failed_tab(&self.http.scripts).unwrap_or_else(|| {
            if self.http.auth.iter().any(|used| used.error.is_some()) {
                super::tabs::Tab::Auth
            } else {
                super::tabs::Tab::Response
            }
        });
        for (name, text) in &finished.captured {
            let source = Source::Captured(finished.name.clone());
            self.http.captured.insert(
                name.clone(),
                Value {
                    text: text.clone(),
                    source,
                },
            );
        }
        self.http.notes.clone_from(&finished.notes);
        self.http.result = match &finished.result {
            Ok(response) => format!("{}\n{response}", finished.name),
            Err(error) => format!("{}\n{error}", finished.name),
        };
        self.dock = Some(Dock::Http);
        self.finish_http_request(finished, ctx);
    }

    /// Remembers the environment picked above a `.http` file.
    fn choose_http_environment(&mut self, relative: PathBuf, choice: Choice) {
        if choice == Choice::None {
            self.http.choices.remove(&relative);
        } else {
            self.http.choices.insert(relative, choice);
        }
        self.persist_session();
    }

    /// The bar above a `.http` file: the environment, the send button, and what is wrong.
    pub(crate) fn http_bar(&mut self, ui: &mut Ui, ctx: &Context, index: usize) {
        if self.editor_focused(ctx) {
            self.convert_pasted_curl(ctx, index);
        }
        let tab = &self.tabs[index];
        let choice = self.http.choice(&tab.relative);
        let loaded = self.http_environment(tab, choice.name());
        let lines = match (&self.workspace, self.http.confirm_ignore) {
            (Some(workspace), true) => ignore::missing(workspace.root()),
            _ => Vec::new(),
        };
        let mut action = None;
        let busy = self.http.job.is_some();
        let panel_open = self.sidebar_open && self.sidebar == crate::Sidebar::Http;
        let open = std::mem::take(&mut self.http.open_picker);
        let bar = Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    action = request_controls(
                        ui,
                        &loaded.environment.names,
                        &choice,
                        busy,
                        open,
                        panel_open,
                    )
                    .or(action.take());
                });
                if self.http.confirm_ignore && !loaded.unignored.is_empty() {
                    action = ignore_question(ui, &lines).or(action.take());
                }
            });
        let edge = bar.response.rect;
        ui.painter().hline(
            edge.x_range(),
            edge.bottom(),
            egui::Stroke::new(1.0, pal().line),
        );
        let relative = tab.relative.clone();
        let first_line = tab.cursor_position().line;
        self.apply_bar(action, relative, first_line, ctx);
        self.http_environment_prompt(ctx);
    }

    fn apply_bar(&mut self, action: Option<Bar>, relative: PathBuf, line: usize, ctx: &Context) {
        match action {
            None => {}
            Some(Bar::Pick(choice)) => self.choose_http_environment(relative, choice),
            Some(Bar::Send) => self.execute_http_at(line, ctx),
            Some(Bar::RunAll) => self.run_all_http(ctx),
            Some(Bar::Panel) => {
                let shown = self.sidebar_open && self.sidebar == crate::Sidebar::Http;
                self.sidebar = crate::Sidebar::Http;
                self.sidebar_open = !shown;
            }
            Some(Bar::CancelIgnore) => self.http.confirm_ignore = false,
            Some(Bar::AddIgnore) => {
                self.http.confirm_ignore = false;
                let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
                    return;
                };
                self.status = match ignore::add(&root) {
                    Ok(_) => t!("http.ignore.done").into_owned(),
                    Err(error) => t!("http.ignore.failed", error = error).into_owned(),
                };
                *self.http.loaded.borrow_mut() = None;
            }
        }
    }

    /// Opens the list of environments above the file.
    pub(crate) fn pick_http_environment(&mut self, _: &str) {
        self.http.open_picker = true;
    }

    /// Opens the file of an environment problem, at its line when it has one.
    pub(crate) fn open_http_problem_file(&mut self, argument: &str) {
        let (file, line) = argument.split_once('\t').unwrap_or((argument, ""));
        match line.parse::<usize>() {
            Ok(line) => self.open_at(
                std::path::Path::new(file),
                language::Position {
                    line: line.saturating_sub(1),
                    character: 0,
                },
            ),
            Err(_) => self.open_tab(std::path::Path::new(file)),
        }
    }

    /// Asks whether to add the private files to `.gitignore`; the bar shows the question.
    pub(crate) fn ask_http_ignore(&mut self, _: &str) {
        self.http.confirm_ignore = true;
    }

    /// Adds `@name = ` at the top of the active file and puts the caret after it.
    pub(crate) fn create_http_variable(&mut self, name: &str) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get_mut(index)) else {
            return;
        };
        let mut line = format!("@{name} = ");
        let caret = line.chars().count();
        line.push('\n');
        if !tab.text.is_empty() && !tab.text.starts_with('@') {
            line.push('\n');
        }
        tab.text.insert_str(0, &line);
        tab.changes += 1;
        tab.queue_jump(caret..caret);
        self.focus_editor = true;
    }

    /// Asks which environment to send in, when the file's choice is to ask.
    fn http_environment_prompt(&mut self, ctx: &Context) {
        let all = self.http.asking_all;
        let (Some(line), Some(index)) = (self.http.asking.or(all.then_some(0)), self.active) else {
            return;
        };
        let tab = &self.tabs[index];
        let names = self.http_environment(tab, None).environment.names.clone();
        let mut picked: Option<Option<String>> = None;
        let mut open = true;
        egui::Window::new(t!("http.ask.title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                if ui.button(t!("http.env.none")).clicked() {
                    picked = Some(None);
                }
                for name in &names {
                    if ui.button(name).clicked() {
                        picked = Some(Some(name.clone()));
                    }
                }
            });
        if !open {
            self.http.asking = None;
            self.http.asking_all = false;
        }
        if let Some(selected) = picked {
            self.http.asking = None;
            self.http.asking_all = false;
            if all {
                self.run_all_http_in(selected.as_deref(), ctx);
            } else {
                self.start_http(line, selected.as_deref(), ctx);
            }
        }
    }

    /// The variables of the active `.http` file and the values captured from responses.
    fn http_variables(&mut self, ui: &mut Ui) {
        let Some(tab) = self
            .active
            .and_then(|index| self.tabs.get(index))
            .filter(|tab| is_http_file(&tab.relative))
        else {
            return;
        };
        let choice = self.http.choice(&tab.relative);
        let loaded = self.http_environment(tab, choice.name());
        let mut all = Scope::new(&tab.text, &self.http.captured, &loaded.environment).all();
        // The settings of the OAuth entries are not variables a request refers to.
        all.retain(|name, _| !name.starts_with("Security."));
        let captured = self.http.captured.clone();
        let mut reveal = self.http.reveal;
        let mut draft = self.http.secret_draft.clone();
        ui.add_space(10.0);
        ui.label(RichText::new(t!("http.vars.title")).strong());
        ui.checkbox(&mut reveal, t!("http.vars.reveal"));
        let mut action = None;
        for (name, value) in &all {
            let hidden = match value.source {
                Source::Secret => true,
                _ => value.source.is_private() && !reveal,
            };
            let text = if hidden {
                "••••••"
            } else {
                &value.text
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).monospace().size(11.5));
                ui.label(RichText::new(text).monospace().size(11.5).color(pal().ink))
                    .on_hover_text(value.source.label());
                if captured.contains_key(name) && ui.small_button("✕").clicked() {
                    action = Some(Vars::Clear(name.clone()));
                }
                if value.source == Source::Secret {
                    if ui.small_button(t!("http.secret.forget")).clicked() {
                        action = Some(Vars::Forget(name.clone()));
                    }
                } else if ui.small_button(t!("http.secret.make")).clicked() {
                    action = Some(Vars::Make(name.clone(), value.text.clone()));
                }
            });
        }
        if all.is_empty() {
            ui.label(RichText::new(t!("http.vars.empty")).color(pal().muted));
        }
        if !captured.is_empty() && ui.button(t!("http.vars.clear")).clicked() {
            action = Some(Vars::ClearAll);
        }
        ui.add_space(6.0);
        ui.label(RichText::new(t!("http.secret.add")).strong());
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut draft.0)
                    .hint_text(t!("http.secret.name"))
                    .desired_width(90.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut draft.1)
                    .password(true)
                    .hint_text(t!("http.secret.value"))
                    .desired_width(90.0),
            );
            if ui.button(t!("http.secret.save")).clicked() {
                action = Some(Vars::Save(draft.0.clone(), draft.1.clone()));
            }
        });
        self.http.reveal = reveal;
        self.http.secret_draft = draft;
        self.apply_vars(action, choice.name());
    }

    fn apply_vars(&mut self, action: Option<Vars>, environment: Option<&str>) {
        let result = match action {
            None => return,
            Some(Vars::Clear(name)) => {
                self.http.captured.remove(&name);
                return;
            }
            Some(Vars::ClearAll) => {
                self.http.captured.clear();
                return;
            }
            Some(Vars::Forget(name)) => self.forget_http_secret(environment, &name),
            Some(Vars::Make(name, value)) => {
                let saved = self.save_http_secret(environment, &name, &value);
                if saved.is_ok() {
                    // The secret now holds the value; the in-memory copy would hide it.
                    self.http.captured.remove(&name);
                }
                saved
            }
            Some(Vars::Save(name, value)) => {
                let saved = self.save_http_secret(environment, &name, &value);
                if saved.is_ok() {
                    self.http.secret_draft = (String::new(), String::new());
                    self.status = t!("http.secret.saved", name = name).into_owned();
                }
                saved
            }
        };
        if let Err(error) = result {
            self.status = error;
        }
    }

    pub(crate) fn http_panel(&mut self, ui: &mut Ui) {
        self.sidebar_header(ui, "HTTP");
        self.http_collection();
        let mut open = None;
        let mut create = false;
        let mut import = false;
        let mut history = false;
        Frame::new().inner_margin(12.0).show(ui, |ui| {
            ui.label(
                RichText::new(t!("http.panel.intro", environment = self.environment))
                    .size(12.0)
                    .color(pal().muted),
            );
            ui.add_space(8.0);
            let collection = self.http.collection.as_deref().unwrap_or_default();
            if collection.is_empty() {
                ui.label(RichText::new(t!("http.panel.empty")).color(pal().muted));
            }
            egui::ScrollArea::vertical()
                .id_salt("http-collection")
                .show(ui, |ui| {
                    for (path, requests) in collection {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(path.display().to_string())
                                .monospace()
                                .size(11.5)
                                .color(pal().muted),
                        );
                        for summary in requests {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{:<6}", summary.method))
                                        .monospace()
                                        .size(11.5)
                                        .color(method_color(&summary.method)),
                                );
                                if ui
                                    .link(RichText::new(&summary.name).color(pal().ink))
                                    .on_hover_text(&summary.target)
                                    .clicked()
                                {
                                    open = Some((path.clone(), summary.line));
                                }
                            });
                        }
                    }
                });
            self.http_variables(ui);
            self.http_tokens_section(ui);
            ui.add_space(10.0);
            create = ui.button(t!("http.panel.new_file")).clicked();
            if ui.button(t!("http.postman.import")).clicked() {
                import = true;
            }
            if ui.button(t!("http.history.open")).clicked() {
                history = true;
            }
            ui.label(
                RichText::new(t!("http.panel.hint"))
                    .size(11.5)
                    .color(pal().muted),
            );
        });
        if let Some((path, line)) = open {
            self.open_at(&path, language::Position { line, character: 0 });
        }
        if create {
            self.create_http_file();
        }
        if import {
            self.import_postman_collection();
        }
        if history {
            self.open_http_history();
        }
    }

    fn create_http_file(&mut self) {
        self.create_http_file_with(&sample());
    }

    /// Writes a new `.http` file with `content` in the project's data folder and opens it.
    pub(super) fn create_http_file_with(&mut self, content: &str) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let dir = root.join(DATA_DIR).join(DIR);
        let mut index = 1;
        let mut path = dir.join("requests.http");
        while path.exists() {
            index += 1;
            path = dir.join(format!("requests-{index}.http"));
        }
        match fs::create_dir_all(&dir).and_then(|()| fs::write(&path, content)) {
            Ok(()) => {
                self.http.collection = None;
                if let Ok(relative) = path.strip_prefix(&root) {
                    self.open_tab(relative);
                }
            }
            Err(error) => self.status = t!("http.error.file", error = error).into_owned(),
        }
    }
}

/// What goes with a request through the sending thread: the scripts that follow it and the
/// values they see.
pub(super) struct Stage {
    pub(super) file: std::path::PathBuf,
    pub(super) post: Vec<script::Script>,
    pub(super) session: Session,
    pub(super) effects: Effects,
}

/// Sends the request, takes what `# @capture` asks for, runs the handlers below it, keeps the
/// exchange in the history and saves the body where `>>` points. What the dock shows is the
/// response, then what was written where. The captured values come back for the application
/// to remember.
pub(super) fn run(
    request: &Request,
    root: &std::path::Path,
    directory: &std::path::Path,
    transport: &Transport,
    limit: usize,
    mut stage: Stage,
) -> Outcome {
    let mut meta = runner::Meta {
        method: request.method.clone(),
        url: request.url.clone(),
        ..runner::Meta::default()
    };
    let response = match send_with(request, transport) {
        Ok(response) => response,
        Err(error) => {
            let mut notes = Vec::new();
            if !request.directives.no_log {
                let history = root.join(DATA_DIR).join(har::HISTORY_DIR);
                if let Err(failed) = har::save_failure(&history, request, &error, limit) {
                    notes.push(t!("http.history.failed", error = failed).into_owned());
                }
            }
            return Outcome {
                result: Err(error),
                captured: Vec::new(),
                notes,
                meta,
                effects: stage.effects,
                refused: false,
                history: None,
            };
        }
    };
    meta.status = Some(response.status);
    meta.elapsed_ms = response.elapsed_ms;
    let shown = response.display();
    let mut captured = Vec::new();
    let mut lines = Vec::new();
    for capture in &request.captures {
        match capture.extract(&response) {
            Ok(text) => {
                lines.push(t!("http.capture.done", name = capture.name).into_owned());
                stage
                    .session
                    .globals
                    .insert(capture.name.clone(), text.clone());
                captured.push((capture.name.clone(), text));
            }
            Err(error) => lines.push(error),
        }
    }
    handle(&response, root, &mut stage);
    // What the handlers set is kept like a capture; it never reaches the history.
    let from_scripts: Vec<(String, String)> = stage
        .effects
        .globals
        .set
        .iter()
        .map(|(name, text)| (name.clone(), text.clone()))
        .collect();
    captured.retain(|(name, _)| !from_scripts.iter().any(|(set, _)| set == name));
    captured.extend(from_scripts);
    let hidden: Vec<String> = captured.iter().map(|(_, text)| text.clone()).collect();
    let history = notes(
        request, &response, root, directory, &hidden, limit, &mut lines,
    );
    Outcome {
        result: Ok(shown),
        captured,
        notes: lines,
        meta,
        effects: stage.effects,
        refused: false,
        history,
    }
}

/// Runs the scripts below a request with its response.
fn handle(response: &Response, root: &std::path::Path, stage: &mut Stage) {
    let data = script::protocol::ResponseData {
        status: response.status,
        headers: response.headers.clone(),
        body: response.text(),
    };
    for script in std::mem::take(&mut stage.post) {
        let mut input = stage.session.input();
        input.response = Some(data.clone());
        let ran = pipeline::run_script(
            &script,
            root,
            &stage.file,
            &mut stage.session,
            &mut stage.effects,
            input,
        );
        stage.effects.runs.push(ran);
    }
}

fn notes(
    request: &Request,
    response: &Response,
    root: &std::path::Path,
    directory: &std::path::Path,
    hidden: &[String],
    limit: usize,
    lines: &mut Vec<String>,
) -> Option<std::path::PathBuf> {
    let mut kept = None;
    if let Some(save) = &request.save {
        match save_body(save, response, directory) {
            Ok(path) => lines.push(t!("http.saved_response", path = path.display()).into_owned()),
            Err(error) => lines.push(error),
        }
    }
    if !request.directives.no_log {
        let history = root.join(DATA_DIR).join(har::HISTORY_DIR);
        match har::save(&history, request, response, hidden, limit) {
            Ok(path) => {
                let path = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                lines.push(t!("http.history.saved", path = path.display()).into_owned());
                kept = Some(path);
            }
            Err(error) => lines.push(t!("http.history.failed", error = error).into_owned()),
        }
    }
    kept
}

/// Where a value came from, and the value itself unless it is private.
fn describe(value: &Value) -> String {
    if value.source.is_private() {
        value.source.label()
    } else {
        format!("{} · {}", value.source.label(), value.text)
    }
}

/// Methods, headers, directives and variables while typing in a `.http` file.
pub fn completions(app: &App, tab: &Document) -> Vec<Local> {
    if !is_http_file(&tab.relative) {
        return Vec::new();
    }
    let choice = app.http.choice(&tab.relative);
    let loaded = app.http_environment(tab, choice.name());
    let scope = Scope::new(&tab.text, &app.http.captured, &loaded.environment);
    let environment: Vec<(String, String)> = scope
        .all()
        .into_iter()
        .filter(|(_, value)| value.source != Source::File)
        .map(|(name, value)| (name, describe(&value)))
        .collect();
    super::suggestions(&tab.text, tab.cursor, &environment)
        .into_iter()
        .map(|suggestion| Local {
            kind: match suggestion.kind {
                SuggestionKind::Method => 2,
                SuggestionKind::Header => 10,
                SuggestionKind::Value => 12,
                SuggestionKind::Variable => 6,
                SuggestionKind::Directive => 14,
            },
            label: suggestion.label,
            detail: suggestion.detail,
            replace: suggestion.replace,
            insert: suggestion.insert,
        })
        .collect()
}

/// What is wrong in a `.http` file: references with no value in the selected environment,
/// environment files that cannot be read, and private files that Git would commit.
pub fn problems(app: &App, tab: &Document) -> Report {
    if !is_http_file(&tab.relative) {
        return Report::default();
    }
    let choice = app.http.choice(&tab.relative);
    let loaded = app.http_environment(tab, choice.name());
    let mut found: Vec<Problem> = Vec::new();
    let scope = Scope::new(&tab.text, &app.http.captured, &loaded.environment);
    for (name, range) in scope.unresolved(&tab.text) {
        let message = if let Some(environment) = choice.name() {
            t!(
                "http.warning.unresolved_in",
                name = &name,
                environment = environment
            )
        } else {
            t!("http.warning.unresolved", name = &name)
        };
        let mut fixes = Vec::new();
        if !loaded.environment.names.is_empty() {
            fixes.push(Fix {
                label: t!("http.warning.pick").into_owned(),
                argument: String::new(),
                run: App::pick_http_environment,
            });
        }
        fixes.push(Fix {
            label: t!("http.warning.create", name = &name).into_owned(),
            argument: name,
            run: App::create_http_variable,
        });
        found.push(Problem {
            range,
            severity: 2,
            message: message.into_owned(),
            detail: None,
            fixes,
        });
    }
    if !loaded.unignored.is_empty() {
        let files: Vec<String> = loaded
            .unignored
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        found.push(Problem {
            range: 0..0,
            severity: 2,
            message: t!("http.ignore.hint", files = files.join(", ")).into_owned(),
            detail: Some(files.join(", ")),
            fixes: vec![Fix {
                label: t!("http.ignore.offer").into_owned(),
                argument: String::new(),
                run: App::ask_http_ignore,
            }],
        });
    }
    found.extend(loaded.environment.problems.iter().map(|problem| {
        let file = problem.file.display().to_string();
        let place = match problem.line {
            Some(line) => format!("{file}:{line}"),
            None => file.clone(),
        };
        let detail = [place, problem.detail.clone()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
        let argument = format!(
            "{file}\t{}",
            problem.line.map_or(String::new(), |line| line.to_string())
        );
        Problem {
            range: 0..0,
            severity: 1,
            message: problem.title.clone(),
            detail: Some(detail).filter(|text| !text.is_empty()),
            fixes: if file.is_empty() {
                Vec::new()
            } else {
                vec![Fix {
                    label: t!("http.problem.open_file").into_owned(),
                    argument,
                    run: App::open_http_problem_file,
                }]
            },
        }
    }));
    Report {
        problems: found,
        context: choice
            .name()
            .map(|name| t!("http.problem.environment", name = name).into_owned()),
    }
}

/// A green play button at every request line of a `.http` file.
pub fn gutter_marks(_app: &App, tab: &Document) -> Vec<GutterMark> {
    if !is_http_file(&tab.relative) {
        return Vec::new();
    }
    let mut lines = super::request_lines(&tab.text);
    lines.extend(plan::run_lines(&tab.text));
    lines.sort_unstable();
    lines
        .into_iter()
        .map(|line| GutterMark {
            line,
            glyph: "▶",
            color: pal().green,
            tooltip: Some(t!("http.run.tooltip").into_owned()),
            action: App::execute_http_at,
            boxed: true,
        })
        .collect()
}

fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => pal().green,
        "POST" => pal().amber,
        "DELETE" => pal().error,
        _ => pal().accent,
    }
}

/// What the variables list can ask for.
enum Vars {
    Clear(String),
    ClearAll,
    /// Move a variable's current value into the credential store.
    Make(String, String),
    Forget(String),
    Save(String, String),
}

/// What the bar can ask for.
enum Bar {
    Pick(Choice),
    Send,
    RunAll,
    Panel,
    AddIgnore,
    CancelIgnore,
}

/// The row of the bar: the environment to pick and the button that sends the request.
fn request_controls(
    ui: &mut Ui,
    names: &[String],
    choice: &Choice,
    busy: bool,
    open: bool,
    panel_open: bool,
) -> Option<Bar> {
    ui.spacing_mut().item_spacing.x = 12.0;
    ui.spacing_mut().interact_size.y = 26.0;
    ui.label(
        RichText::new(t!("http.bar.environment"))
            .size(12.5)
            .color(pal().muted),
    );
    let mut action = environment_selector(ui, names, choice, open).map(Bar::Pick);
    let send = ui
        .add_enabled(
            !busy,
            crate::theme::primary(
                egui::Button::new(RichText::new(format!("▶  {}", t!("editor.http.send"))).strong())
                    .corner_radius(6)
                    .min_size(egui::vec2(104.0, 26.0)),
            ),
        )
        .on_hover_text(t!("editor.http.send.tooltip"));
    if send.clicked() {
        action = Some(Bar::Send);
    }
    let shortcut = if cfg!(target_os = "macos") {
        "⌘ ↵"
    } else {
        "Ctrl ↵"
    };
    ui.label(RichText::new(shortcut).size(12.0).color(pal().muted));
    let run_all = ui
        .add_enabled(
            !busy,
            crate::theme::compact(format!("⏭  {}", t!("http.bar.run_all")))
                .min_size(egui::vec2(0.0, 26.0)),
        )
        .on_hover_text(t!("http.bar.run_all.tooltip"));
    if run_all.clicked() {
        action = Some(Bar::RunAll);
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let panel = crate::theme::compact(format!("◧  {}", t!("http.bar.panel")))
            .selected(panel_open)
            .min_size(egui::vec2(0.0, 26.0));
        if ui
            .add(panel)
            .on_hover_text(t!("http.bar.panel.tooltip"))
            .clicked()
        {
            action = Some(Bar::Panel);
        }
    });
    action
}

/// The selector with "No environment", each name, and "Select environment before run".
fn environment_selector(
    ui: &mut Ui,
    names: &[String],
    choice: &Choice,
    open: bool,
) -> Option<Choice> {
    let label = match choice {
        Choice::None => t!("http.env.none").into_owned(),
        Choice::Ask => t!("http.env.ask").into_owned(),
        Choice::Named(name) => name.clone(),
    };
    let mut picked = choice.clone();
    let combo = egui::ComboBox::from_id_salt("http-environment")
        .width(150.0)
        .selected_text(RichText::new(label).strong())
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut picked, Choice::None, t!("http.env.none"));
            for name in names {
                ui.selectable_value(&mut picked, Choice::Named(name.clone()), name);
            }
            ui.selectable_value(&mut picked, Choice::Ask, t!("http.env.ask"));
        });
    if open {
        egui::Popup::open_id(ui.ctx(), combo.response.id.with("popup"));
    }
    (picked != *choice).then_some(picked)
}

/// The question under the bar before the private files are added to `.gitignore`.
fn ignore_question(ui: &mut Ui, lines: &[&'static str]) -> Option<Bar> {
    let mut action = None;
    ui.spacing_mut().interact_size.y = 22.0;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(t!("http.ignore.ask", lines = lines.join(", "))).size(11.5));
        if ui.small_button(t!("http.ignore.add")).clicked() {
            action = Some(Bar::AddIgnore);
        }
        if ui.small_button(t!("http.ignore.cancel")).clicked() {
            action = Some(Bar::CancelIgnore);
        }
    });
    action
}

/// The credential store's account of a secret: the project, the environment and the name.
fn secret_account(root: &std::path::Path, environment: Option<&str>, name: &str) -> String {
    format!(
        "{}|{}|{name}",
        root.display(),
        environment.unwrap_or_default()
    )
}
