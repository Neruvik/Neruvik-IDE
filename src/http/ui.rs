use super::{
    Captured, Choice, Environment, Reply, Request, Response, Scope, Source, SuggestionKind,
    Summary, Transport, Value, cookies, har, ignore, is_http_file, live, oauth,
    pipeline::{self, Effects, Session},
    plan, request_at, runner, save_body, script, secrets, send_reply,
    sent::Sent,
    stream,
};
use crate::button::{ActionButton, IconButton};
use crate::choose::{Choose, Picked};
use crate::dialog::{Answer, Confirm};
use crate::drop_down::DropDown;
use crate::message::Message;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{
    App, Context, Dock, Document, Frame, PathBuf, Receiver, RichText, TryRecvError, Ui,
    completion::Local,
    fs, language, pal,
    problems::{Fix, Problem, Report},
};
use neruvik::DATA_DIR;
use neruvik_editor::gutter::{ColorRole, Icon, Mark, Place};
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
    /// What was sent; none when nothing was.
    pub(super) sent: Option<Arc<Sent>>,
    /// The file of the history that holds the exchange.
    pub(super) history: Option<PathBuf>,
    /// The file that holds the body of the response, and how the view shows it.
    pub(super) body: Option<super::body_file::Info>,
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
    /// What was sent; none when nothing was.
    pub(super) sent: Option<Arc<Sent>>,
    /// The file of the history that holds the exchange.
    pub(super) history: Option<PathBuf>,
    /// The file that holds the body of the response, and how the view shows it.
    pub(super) body: Option<super::body_file::Info>,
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
    /// The keyring is read off the interface thread: the rows as far as known, and the tokens
    /// when they arrive.
    pub(super) reading: RefCell<Option<TokenRead>>,
}

/// A read of the stored tokens that is under way.
pub(super) struct TokenRead {
    pub(super) key: (PathBuf, Option<String>),
    pub(super) rows: Vec<TokenRow>,
    pub(super) tokens: Receiver<Vec<Option<oauth::Token>>>,
}

impl Default for Tokens {
    fn default() -> Self {
        Self {
            store: Arc::new(oauth::Keyring::default()),
            browser: None,
            job: None,
            status: RefCell::new(None),
            reading: RefCell::new(None),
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

/// An environment to choose, or none.
struct Offer {
    name: Option<String>,
    about: String,
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of what the panel is waiting for"
)]
pub struct Panel {
    pub job: Option<Receiver<Finished>>,
    /// The session of a stream that is being followed: what the thread of the request tells
    /// the interface, and where the interface asks it to stop.
    pub(super) live: Option<live::Handle>,
    /// The events of the stream shown, kept after it ends until the next request is sent.
    pub(super) stream: Option<live::View>,
    /// The WebSocket session shown: its messages stay after it ends, until the next request.
    pub(super) socket: Option<super::websocket::View>,
    /// Where the request of the session shown was sent from, so that it can be sent again.
    pub(super) socket_origin: Option<super::socket_view::Origin>,
    pub result: String,
    /// What the request of the response shown spoke.
    pub(super) protocol: super::Protocol,
    /// The errors of a GraphQL response shown, found once when the response arrives.
    pub(super) graphql_errors: Option<super::graphql::Errors>,
    /// The scripts that ran for the response shown, with their output.
    pub scripts: Vec<script::Run>,
    /// The tokens the request of the response shown used.
    pub(super) auth: Vec<oauth::Used>,
    /// Where tokens are kept, how a browser is opened, and the button that is working.
    pub(super) tokens: Tokens,
    /// The request of the response shown, or the one that is on its way.
    pub(super) sent: Option<Arc<Sent>>,
    /// The header of the panel has the state of the response in this frame.
    pub(super) facts_shown: bool,
    /// The dock is low, and shows what it can in fewer rows.
    pub(super) low: bool,
    /// The earlier exchanges, as the dock lists those of one request.
    pub(super) past: super::past_view::Past,
    /// The history file of the response shown, relative to the project.
    pub(super) history_file: Option<PathBuf>,
    /// The body of the response shown: its file, the colored lines, the picture and the search.
    pub(super) response: super::response_body::Shown,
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
    /// What the question about the environment offers, read when it opens.
    offers: Option<Vec<Offer>>,
    /// The environment that the last question about each file was answered with.
    last_asked: BTreeMap<PathBuf, Option<String>>,
    /// A run with scripts that waits for the person to trust the project.
    pub(super) trust_ask: Option<super::runner::TrustAsk>,
    /// The proxy password typed in Settings, until it is saved to the credential store.
    pub(crate) proxy_password: String,
    /// Which sections of the panel are folded: requests, variables, tokens, other files.
    pub(super) folded: [bool; 4],
    /// Whether the person was asked to add the private files to `.gitignore`.
    confirm_ignore: bool,
    /// Open the list of environments on the next frame.
    open_picker: bool,
    /// Whether private values are shown in the variables list.
    pub(super) reveal: bool,
    /// The dialog of a new secret.
    pub(super) secret_form: Option<super::secret_form::Form>,
    /// What the requests of the panel are filtered by.
    pub(super) search: String,
    pub(super) loaded: RefCell<Option<Rc<Loaded>>>,
    /// The secrets read from the credential store for one environment, until they change.
    secrets: RefCell<Option<Stored>>,
}

impl Panel {
    /// Whether an answer, a run of requests or a stream can be shown.
    pub(crate) fn has_result(&self) -> bool {
        !self.result.is_empty()
            || self.batch.is_some()
            || self.stream.is_some()
            || self.socket.is_some()
    }

    /// Says what the request of `result` spoke, and for GraphQL reads the errors of the
    /// response once, so that drawing a frame does not parse it again.
    pub(super) fn show_protocol(&mut self, protocol: super::Protocol) {
        self.protocol = protocol;
        self.graphql_errors = (protocol == super::Protocol::GraphQl)
            .then(|| super::view::graphql_errors(&self.result))
            .flatten();
    }

    /// Whether the response has tabs: it does when it is known what was sent.
    pub(super) fn has_tabs(&self) -> bool {
        self.sent.is_some() || self.has_script_tabs()
    }

    /// Whether the tabs of the scripts and the tokens are among them: they are when a script ran
    /// for the response or a token was used.
    pub(super) fn has_script_tabs(&self) -> bool {
        !self.scripts.is_empty() || !self.auth.is_empty()
    }

    /// Whether a stream is open and can be stopped. A request that is only waiting for its
    /// response has a session too, but nothing to stop yet; and a stream that has closed only
    /// waits for its handlers and its history entry.
    pub(super) fn stream_open(&self) -> bool {
        self.live.is_some()
            && (self.stream.as_ref().is_some_and(live::View::is_open)
                || self
                    .socket
                    .as_ref()
                    .is_some_and(super::websocket::View::is_live))
    }

    pub fn choice(&self, relative: &std::path::Path) -> Choice {
        self.choices.get(relative).cloned().unwrap_or_default()
    }
}

impl App {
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
        if !is_http_file(&tab.relative) {
            return;
        }
        if self.http.job.is_some() {
            self.tell_if_streaming();
            return;
        }
        match self.http.choice(&tab.relative) {
            Choice::Ask => self.http.asking = Some(line),
            choice => self.start_http(line, choice.name(), ctx),
        }
    }

    /// A request cannot be sent while a stream is open: says so, and how to end it.
    pub(super) fn tell_if_streaming(&mut self) {
        if self.http.stream_open() {
            self.status = t!("http.stream.busy").into_owned();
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
            template: std::mem::take(&mut request.origin.template),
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
            transport: self.http_host.client(),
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
        self.poll_live();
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
                sent: None,
                history: None,
                body: None,
            },
        };
        self.http.job = None;
        // What the stream said before it ended comes first.
        self.poll_live();
        self.http.live = None;
        self.http.history_file.clone_from(&finished.history);
        self.http.sent.clone_from(&finished.sent);
        self.http.response = super::response_body::Shown::new(finished.body.clone());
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
        *self.http.tokens.reading.borrow_mut() = None;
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
        self.http.show_protocol(finished.meta.protocol);
        self.panels.show(Dock::Http);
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
        let streaming = self.http.stream_open();
        let panel_open = self.panels.shows(crate::tool_windows::Panel::Http);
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
                        (busy, streaming),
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
        self.http_trust_prompt(ctx);
    }

    fn apply_bar(&mut self, action: Option<Bar>, relative: PathBuf, line: usize, ctx: &Context) {
        match action {
            None => {}
            Some(Bar::Pick(choice)) => self.choose_http_environment(relative, choice),
            Some(Bar::Send) => self.execute_http_at(line, ctx),
            Some(Bar::Stop) => self.stop_http_stream(),
            Some(Bar::RunAll) => self.run_all_http(ctx),
            Some(Bar::Panel) => {
                self.panels.toggle(crate::tool_windows::Panel::Http);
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

    /// Asks whether to trust the project, when a run is about to use scripts and it is not.
    fn http_trust_prompt(&mut self, ctx: &Context) {
        if self.http.trust_ask.is_none() {
            return;
        }
        let question = Confirm::new(
            "http-trust-scripts",
            t!("http.trust.title"),
            t!("http.trust.run"),
        );
        let answer = question
            .caution()
            .cancel(t!("http.trust.cancel"))
            .show(ctx, |ui| {
                ui.label(t!("http.trust.explain"));
            });
        let Some(answer) = answer else {
            return;
        };
        let ask = self.http.trust_ask.take();
        if answer != Answer::Confirm {
            return;
        }
        if let Some(workspace) = &mut self.workspace {
            workspace.trust.http_scripts = true;
        }
        self.save_trust();
        if let Some(ask) = ask {
            self.begin_http_run(
                &ask.file,
                ask.steps,
                ask.multi,
                ask.selected.as_deref(),
                ctx,
            );
        }
    }

    /// Asks which environment to send in, when the file's choice is to ask.
    fn http_environment_prompt(&mut self, ctx: &Context) {
        let all = self.http.asking_all;
        let (Some(line), Some(index)) = (self.http.asking.or(all.then_some(0)), self.active) else {
            return;
        };
        let relative = self.tabs[index].relative.clone();
        let offers = self.http.offers.take();
        let offers = offers.unwrap_or_else(|| self.http_offers(&relative));
        let file = crate::name(&relative);
        let about = if all {
            t!("http.ask.all", file = file)
        } else {
            let request = super::summary_at(&self.tabs[index].text, line);
            let (request, line) = request.map_or((String::new(), line), |request| {
                (
                    format!("{} {}", request.method, request.target),
                    request.line,
                )
            });
            t!(
                "http.ask.line",
                request = request,
                file = file,
                line = line + 1
            )
        };
        let mut dialog = Choose::new("http-environment", t!("http.ask.title"))
            .about(about)
            .always(t!("http.ask.always"));
        let last = self.http.last_asked.get(&relative);
        for offer in &offers {
            let label = offer.name.clone();
            let label = label.unwrap_or_else(|| t!("http.env.none").into_owned());
            let mark = if last == Some(&offer.name) {
                t!("http.ask.last").into_owned()
            } else {
                String::new()
            };
            dialog = dialog.option(label, &offer.about, mark);
        }
        let Some(picked) = dialog.show(ctx) else {
            self.http.offers = Some(offers);
            return;
        };
        self.http.asking = None;
        self.http.asking_all = false;
        let Picked::Option { index, always } = picked else {
            return;
        };
        let selected = offers[index].name.clone();
        self.http
            .last_asked
            .insert(relative.clone(), selected.clone());
        if always {
            let choice = selected.clone().map_or(Choice::None, Choice::Named);
            self.choose_http_environment(relative, choice);
        }
        if all {
            self.run_all_http_in(selected.as_deref(), ctx);
        } else {
            self.start_http(line, selected.as_deref(), ctx);
        }
    }

    /// What there is to choose from for a file: the environment used last, the others, and none.
    fn http_offers(&self, relative: &std::path::Path) -> Vec<Offer> {
        let Some(root) = self.workspace.as_ref().map(crate::Workspace::root) else {
            return Vec::new();
        };
        let directory = root.join(relative);
        let directory = directory.parent().unwrap_or(root);
        let project = self.variables();
        // Without the secrets: the credential store can ask the person to unlock it.
        let load = |name: Option<&str>| Environment::load(directory, root, name, &project);
        let none = load(None);
        let names = none.names.iter().cloned().map(Some);
        let mut offers: Vec<_> = names
            .chain([None])
            .map(|name| Offer {
                about: match name.as_deref() {
                    Some(selected) => load(Some(selected)).summary(),
                    None => none.summary(),
                },
                name,
            })
            .collect();
        if let Some(last) = self.http.last_asked.get(relative) {
            offers.sort_by_key(|offer| offer.name != *last);
        }
        offers
    }

    pub(super) fn apply_vars(&mut self, action: Option<Vars>, environment: Option<&str>) {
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
        };
        if let Err(error) = result {
            self.status = error;
        }
    }

    pub(super) fn create_http_file(&mut self) {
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
    /// Where a response that turns out to be an event stream is followed. Without one, as in a
    /// run of several requests, a stream is closed as soon as it is recognised.
    pub(super) live: Option<live::Link>,
}

/// A request that got no response: what the history and the dock say about it.
pub(super) fn failure(
    request: &Request,
    error: String,
    root: &std::path::Path,
    limit: super::har::Retention,
    (meta, effects): (runner::Meta, Effects),
) -> Outcome {
    let mut notes = Vec::new();
    if !request.directives.no_log {
        let history = root.join(DATA_DIR).join(har::HISTORY_DIR);
        if let Err(failed) = har::save_failure(&history, request, &error, limit) {
            notes.push(t!("http.history.failed", error = failed).into_owned());
        }
    }
    Outcome {
        result: Err(error),
        captured: Vec::new(),
        notes,
        meta,
        effects,
        refused: false,
        sent: Some(Arc::new(Sent::new(request, None, &[]))),
        history: None,
        body: None,
    }
}

/// Sends the request, takes what `# @capture` asks for, runs the handlers below it, keeps the
/// exchange in the history and saves the body where `>>` points. What the dock shows is the
/// response, then what was written where. The captured values come back for the application
/// to remember.
///
/// A response that is an event stream is followed to its end on the stage's link, and what it
/// received is its body.
pub(super) fn run(
    request: &Request,
    root: &std::path::Path,
    directory: &std::path::Path,
    transport: &Transport,
    limit: super::har::Retention,
    mut stage: Stage,
) -> Outcome {
    if let Some(link) = &stage.live {
        link.emit(live::Up::Sent(Arc::new(Sent::new(request, None, &[]))));
    }
    if request.protocol == super::Protocol::WebSocket {
        return super::ws_session::run(request, root, transport, limit, stage);
    }
    let mut meta = runner::Meta {
        method: request.method.clone(),
        url: request.url.clone(),
        protocol: request.protocol,
        ..runner::Meta::default()
    };
    let reply = match send_reply(request, transport) {
        Ok(reply) => reply,
        Err(error) => return failure(request, error, root, limit, (meta, stage.effects)),
    };
    let mut lines = Vec::new();
    let (response, streamed) = match reply {
        Reply::Whole(response) => (response, None),
        Reply::Stream(opened) => {
            meta.protocol = super::Protocol::Sse;
            let (response, streamed) = stream::receive(opened, stage.live.as_ref(), &mut lines);
            (response, Some(streamed))
        }
    };
    meta.status = Some(response.status);
    meta.elapsed_ms = response.elapsed_ms;
    let shown = response.display();
    if response.is_partial() && streamed.is_none() {
        lines.push(
            t!(
                "http.response.partial_body",
                size = super::body_file::size_text(response.size()),
                seen = super::body_file::size_text(response.body.len() as u64)
            )
            .into_owned(),
        );
    }
    let mut captured = Vec::new();
    if streamed.is_some() {
        if !request.captures.is_empty() {
            lines.push(t!("http.stream.no_capture").into_owned());
        }
    } else {
        capture_values(request, &response, &mut stage, &mut captured, &mut lines);
    }
    if streamed.as_ref().is_none_or(|streamed| streamed.followed) {
        handle(&response, root, &mut stage, streamed.is_some());
    }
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
    let sent = Sent::new(request, response.sent_cookie.as_deref(), &hidden);
    let marked;
    let kept = if streamed.is_some() {
        marked = Request {
            protocol: super::Protocol::Sse,
            ..request.clone()
        };
        &marked
    } else {
        request
    };
    let (history, body) = notes(
        (kept, &response),
        (root, directory),
        &hidden,
        limit,
        streamed.as_ref().map(|streamed| streamed.facts),
        &mut lines,
    );
    Outcome {
        result: Ok(shown),
        captured,
        notes: lines,
        meta,
        effects: stage.effects,
        refused: false,
        sent: Some(Arc::new(sent)),
        history,
        body,
    }
}

/// Takes what `# @capture` asks for, and tells the scripts about it.
fn capture_values(
    request: &Request,
    response: &Response,
    stage: &mut Stage,
    captured: &mut Vec<(String, String)>,
    lines: &mut Vec<String>,
) {
    for capture in &request.captures {
        match capture.extract(response) {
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
}

/// Runs the scripts below a request with its response. For a stream the response is the lines
/// it received, and the script can walk through its lines and events.
fn handle(response: &Response, root: &std::path::Path, stage: &mut Stage, stream: bool) {
    let text = response.text();
    let stream = stream.then(|| script::protocol::StreamData {
        lines: text.lines().map(str::to_owned).collect(),
        events: super::sse::events(&text)
            .into_iter()
            .map(|event| script::protocol::StreamEvent {
                event: event.name,
                data: event.data,
                id: event.id,
            })
            .collect(),
    });
    let data = script::protocol::ResponseData {
        status: response.status,
        headers: response.headers.clone(),
        body: text,
        stream,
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

/// What the exchange left on disk: the history entry, and the file of the body.
type Kept = (Option<std::path::PathBuf>, Option<super::body_file::Info>);

fn notes(
    (request, response): (&Request, &Response),
    (root, directory): (&std::path::Path, &std::path::Path),
    hidden: &[String],
    limit: har::Retention,
    stream: Option<har::StreamFacts>,
    lines: &mut Vec<String>,
) -> Kept {
    let mut kept = None;
    let mut file = None;
    if let Some(save) = &request.save {
        match save_body(save, response, directory) {
            Ok(path) => lines.push(t!("http.saved_response", path = path.display()).into_owned()),
            Err(error) => lines.push(error),
        }
    }
    if !request.directives.no_log {
        let history = root.join(DATA_DIR).join(har::HISTORY_DIR);
        let saved = match stream {
            Some(facts) => har::save_stream(&history, request, response, facts, hidden, limit),
            None => har::save(&history, request, response, hidden, limit),
        };
        match saved {
            Ok(path) => {
                file = har::body_path(&path)
                    .map(|body| body.strip_prefix(root).unwrap_or(&body).to_path_buf());
                let path = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                kept = Some(path);
            }
            Err(error) => lines.push(t!("http.history.failed", error = error).into_owned()),
        }
    }
    if file.is_none() {
        file = keep_last(response, root, lines);
    }
    if let Some(stored) = response.stored.as_ref().filter(|_| file.is_none()) {
        // Nowhere to keep it: do not leave the spool file behind.
        let _ = fs::remove_file(&stored.path);
    }
    let info = file.map(|file| body_info(response, file));
    (kept, info)
}

/// The body of a response that is not in the history: it stays in a folder of its own, which
/// holds only the last one.
fn keep_last(
    response: &Response,
    root: &std::path::Path,
    lines: &mut Vec<String>,
) -> Option<std::path::PathBuf> {
    let stored = response
        .stored
        .as_ref()
        .filter(|stored| stored.path.exists())?;
    let folder = root.join(DATA_DIR).join(super::body_file::LAST_DIR);
    let _ = fs::remove_dir_all(&folder);
    let extension = super::body_file::extension(response.header("content-type"));
    match super::body_file::place(stored, &folder, extension) {
        Ok(path) => Some(path.strip_prefix(root).unwrap_or(&path).to_path_buf()),
        Err(error) => {
            lines.push(t!("http.response.file_failed", error = error).into_owned());
            None
        }
    }
}

fn body_info(response: &Response, file: std::path::PathBuf) -> super::body_file::Info {
    use super::body_file::{FULL_VIEW_LIMIT, Kind, media_type};
    let kind = response.kind();
    super::body_file::Info {
        file,
        size: response.size(),
        mime: media_type(response.header("content-type")),
        kind,
        preview_only: kind == Kind::Text && response.size() > FULL_VIEW_LIMIT,
        limit_hit: response
            .stored
            .as_ref()
            .is_some_and(|stored| stored.limit_hit),
    }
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
    super::suggestions(&tab.text, tab.view.cursor, &environment)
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
pub fn gutter_marks(_app: &App, tab: &Document) -> Vec<Mark> {
    if !is_http_file(&tab.relative) {
        return Vec::new();
    }
    let mut lines = super::request_lines(&tab.text);
    lines.extend(plan::run_lines(&tab.text));
    lines.sort_unstable();
    lines
        .into_iter()
        .map(|line| Mark {
            line,
            icon: Icon::Glyph("▶"),
            role: ColorRole::Success,
            place: Place::Button,
            tooltip: Some(t!("http.run.tooltip").into_owned()),
            action: Some(crate::gutter::SEND_REQUEST),
        })
        .collect()
}

/// What the variables list can ask for.
pub(super) enum Vars {
    Clear(String),
    ClearAll,
    /// Move a variable's current value into the credential store.
    Make(String, String),
    Forget(String),
}

/// What the bar can ask for.
enum Bar {
    Pick(Choice),
    Send,
    /// End the stream that is open.
    Stop,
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
    (busy, streaming): (bool, bool),
    open: bool,
    panel_open: bool,
) -> Option<Bar> {
    ui.spacing_mut().item_spacing.x = 12.0;
    ui.spacing_mut().interact_size.y = 26.0;
    // The texts beside the controls leave first, then those of the less common buttons.
    let room = ui.available_width();
    let (wide, icons) = (room >= 640.0, room < 500.0);
    if wide {
        ui.label(
            RichText::new(t!("http.bar.environment"))
                .size(text::SMALL)
                .color(pal().muted),
        );
    }
    let mut action = environment_selector(ui, names, choice, open).map(Bar::Pick);
    let send = ui
        .add_enabled(
            !busy,
            ActionButton::primary(t!("editor.http.send"))
                .toolbar()
                .icon(MenuIcon::Play)
                .min_width(if wide { 104.0 } else { 0.0 }),
        )
        .on_hover_text(t!("editor.http.send.tooltip"));
    if send.clicked() {
        action = Some(Bar::Send);
    }
    if streaming {
        let stop = ActionButton::secondary(t!("http.stream.stop"))
            .name(t!("http.stream.stop.access"))
            .toolbar()
            .icon(MenuIcon::Stop);
        if ui
            .add(stop)
            .on_hover_text(t!("http.stream.stop.tooltip"))
            .clicked()
        {
            action = Some(Bar::Stop);
        }
    }
    let shortcut = if cfg!(target_os = "macos") {
        "⌘ ↵"
    } else {
        "Ctrl ↵"
    };
    if !streaming && wide {
        ui.label(RichText::new(shortcut).size(text::SMALL).color(pal().muted));
    }
    let run_all = if icons {
        let all = IconButton::new(MenuIcon::PlayInBackground, t!("http.bar.run_all"));
        ui.add_enabled(!busy, all.hint(t!("http.bar.run_all.tooltip")))
    } else {
        let all = ActionButton::secondary(t!("http.bar.run_all")).toolbar();
        ui.add_enabled(!busy, all.icon(MenuIcon::PlayInBackground))
            .on_hover_text(t!("http.bar.run_all.tooltip"))
    };
    if run_all.clicked() {
        action = Some(Bar::RunAll);
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let panel = if icons {
            let panel = IconButton::new(MenuIcon::PanelRight, t!("http.bar.panel"));
            ui.add(
                panel
                    .hint(t!("http.bar.panel.tooltip"))
                    .selected(panel_open),
            )
        } else {
            let panel = ActionButton::toggle(t!("http.bar.panel"), panel_open).toolbar();
            ui.add(panel.icon(MenuIcon::PanelRight))
                .on_hover_text(t!("http.bar.panel.tooltip"))
        };
        if panel.clicked() {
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
    let named = names.iter();
    let named = named.map(|name| (Choice::Named(name.clone()), name.clone()));
    let options = std::iter::once((Choice::None, t!("http.env.none").into_owned()))
        .chain(named)
        .chain([(Choice::Ask, t!("http.env.ask").into_owned())]);
    let list = DropDown::new(t!("http.env.choose"), options).width(150.0);
    let list = if let Choice::Named(name) = choice {
        list.shown(name)
    } else {
        list
    };
    let picked = list.toolbar().open(open).draw(ui, choice).picked;
    picked.filter(|picked| picked != choice)
}

/// The question under the bar before the private files are added to `.gitignore`.
fn ignore_question(ui: &mut Ui, lines: &[&'static str]) -> Option<Bar> {
    let mut action = None;
    ui.add_space(6.0);
    let question = t!("http.ignore.ask", lines = lines.join(", "));
    Message::info(question).show_with(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let add = ActionButton::secondary(t!("http.ignore.add")).toolbar();
            if ui.add(add).clicked() {
                action = Some(Bar::AddIgnore);
            }
            let cancel = ActionButton::secondary(t!("http.ignore.cancel")).toolbar();
            if ui.add(cancel).clicked() {
                action = Some(Bar::CancelIgnore);
            }
        });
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
