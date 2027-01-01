//! Running more than one request: "Run all", `run` and `import` lines, and `# @foreach`.
//!
//! A run is a queue of steps. Each step is turned into a request just before it is sent, so
//! a request sees what the requests before it captured and the cookies they received. The
//! run stops at the first transport error; an answer with an error status does not stop it.

use super::{
    Choice, Request, Scope, Transport, cookies, live,
    network::{Network, Proxy},
    oauth,
    pipeline::{self, Deferred, Effects, Scripts},
    plan::{self, Item, Run, Target},
    resolve::scripts_at,
    script::{Iteration, Limits},
    summaries,
    ui::{Finished, Outcome, Stage, run},
    vars::substitute,
};
use crate::button::ActionButton;
use crate::list_row::ListRow;
use crate::theme::row;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Color32, Context, Dock, Frame, PathBuf, RichText, Ui, mpsc, pal};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Component, Path},
    sync::Arc,
    time::{Duration, Instant},
};

/// The most steps one run takes, so that a file that runs itself ends.
const MAX_STEPS: usize = 500;

/// The service name of the proxy password in the system's credential store.
const SERVICE: &str = "neruvik-http";

/// What is known about a request that was sent.
#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub elapsed_ms: u128,
    pub protocol: super::Protocol,
    /// The request was not sent, because a run does not start live sessions.
    pub skipped: bool,
}

#[derive(Clone, Debug)]
pub(super) enum Kind {
    /// The request whose request line is at this line.
    Request(usize),
    /// Every request of the file.
    File,
    /// The request of this name, in the file or one of its imports.
    Named(String),
}

/// A run that waits for the person to trust the project before its scripts may run.
pub(super) struct TrustAsk {
    pub(super) file: PathBuf,
    pub(super) steps: Vec<Step>,
    pub(super) multi: bool,
    pub(super) selected: Option<String>,
}

/// One thing the run will do.
#[derive(Clone, Debug)]
pub(super) struct Step {
    file: PathBuf,
    kind: Kind,
    overrides: BTreeMap<String, String>,
    /// Whether `# @foreach` was already applied to this step.
    expanded: bool,
}

/// How a request of the run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Done { status: u16, elapsed_ms: u128 },
    Failed(String),
    Skipped,
}

/// A line of the results.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub method: String,
    pub target: String,
    pub state: State,
    /// The response as the dock shows it, behind the name.
    pub text: String,
    pub notes: Vec<String>,
    pub captured: Vec<String>,
    /// The scripts that ran for the request, with their output.
    pub scripts: Vec<super::script::Run>,
    /// The tokens the request used.
    pub auth: Vec<oauth::Used>,
    pub protocol: super::Protocol,
    /// The file of the body of the response, and how the view shows it.
    pub body: Option<super::body_file::Info>,
    /// What was sent; none when nothing was.
    pub sent: Option<std::sync::Arc<super::sent::Sent>>,
}

/// The requests of one run and what came of them.
pub struct Batch {
    title: String,
    queue: VecDeque<Step>,
    pub rows: Vec<Row>,
    /// Whether the results are shown as a list, and not as one response.
    pub multi: bool,
    started: Instant,
    elapsed: Option<Duration>,
    /// The transport error that ended the run.
    stopped: Option<String>,
    /// The row whose response is open.
    pub opened: Option<usize>,
    /// The row whose data the response view holds now.
    shown: Option<usize>,
    steps: usize,
    environment: Option<String>,
    /// Whether a live session was left out, which the list explains under its rows.
    pub(super) skipped_live: bool,
}

impl Batch {
    /// Whether the response view holds the row that is open.
    pub(super) fn is_shown(&self) -> bool {
        self.opened.is_some() && self.opened == self.shown
    }

    fn new(title: String, steps: Vec<Step>, multi: bool, environment: Option<String>) -> Self {
        Self {
            title,
            queue: steps.into(),
            rows: Vec::new(),
            multi,
            started: Instant::now(),
            elapsed: None,
            stopped: None,
            opened: None,
            shown: None,
            steps: 0,
            environment,
            skipped_live: false,
        }
    }

    pub fn finished(&self) -> bool {
        self.elapsed.is_some()
    }

    fn finish(&mut self) {
        self.elapsed = Some(self.started.elapsed());
    }

    fn fail(&mut self, name: String, error: String) {
        self.rows.push(Row {
            name,
            method: String::new(),
            target: String::new(),
            state: State::Failed(error),
            text: String::new(),
            notes: Vec::new(),
            captured: Vec::new(),
            scripts: Vec::new(),
            auth: Vec::new(),
            protocol: super::Protocol::default(),
            body: None,
            sent: None,
        });
    }

    /// Lists the request at `line` as skipped when a run is not to send it: a run does not start
    /// live sessions, so the row says so and the run goes on. Whether it was.
    fn skip_live(&mut self, text: &str, line: usize) -> bool {
        let found = self.multi.then(|| {
            summaries(text)
                .into_iter()
                .find(|found| found.line == line && found.method == super::syntax::WEBSOCKET)
        });
        let Some(Some(found)) = found else {
            return false;
        };
        self.skip(found.name, found.method, &found.target);
        true
    }

    /// Lists a request that a run does not send; a WebSocket session is the only one so far.
    fn skip(&mut self, name: String, method: String, target: &str) {
        let socket = method == super::syntax::WEBSOCKET;
        self.rows.push(Row {
            name,
            method: if socket { "WS".to_owned() } else { method },
            target: short_target(target),
            state: State::Skipped,
            text: String::new(),
            notes: Vec::new(),
            captured: Vec::new(),
            scripts: Vec::new(),
            auth: Vec::new(),
            protocol: if socket {
                super::Protocol::WebSocket
            } else {
                super::Protocol::default()
            },
            body: None,
            sent: None,
        });
        self.skipped_live |= socket;
    }

    fn errors(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row.state, State::Failed(_)))
            .count()
    }

    fn sent(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.state != State::Skipped)
            .count()
    }
}

/// `dir/./a/../b.http` as `dir/b.http`, without asking the file system.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The file `target` names, from the folder of the file `from`.
fn sibling(from: &Path, target: &str) -> PathBuf {
    normalize(&from.parent().unwrap_or(Path::new("")).join(target))
}

impl Step {
    /// The request whose request line is `line` of `file`.
    pub(super) fn request(file: PathBuf, line: usize) -> Self {
        Self {
            file,
            kind: Kind::Request(line),
            overrides: BTreeMap::new(),
            expanded: false,
        }
    }
}

fn step_for_run(file: &Path, run: &Run, inherited: &BTreeMap<String, String>) -> Step {
    let mut overrides = inherited.clone();
    overrides.extend(run.overrides.clone());
    match &run.target {
        Target::File(path) => Step {
            file: sibling(file, path),
            kind: Kind::File,
            overrides,
            expanded: false,
        },
        Target::Named(name) => Step {
            file: file.to_path_buf(),
            kind: Kind::Named(name.clone()),
            overrides,
            expanded: false,
        },
    }
}

/// `/path?query` of a URL, which is what the results list shows. A request that was never
/// resolved shows its path behind the `{{host}}` it starts with.
fn short_target(url: &str) -> String {
    url::Url::parse(url).map_or_else(
        |_| match url
            .strip_prefix("{{")
            .and_then(|rest| rest.split_once("}}"))
        {
            Some((_, path)) => path.to_owned(),
            None => url.to_owned(),
        },
        |parsed| match parsed.query() {
            Some(query) => format!("{}?{query}", parsed.path()),
            None => parsed.path().to_owned(),
        },
    )
}

impl App {
    /// The text of a `.http` file: what the open tab holds, or the file.
    pub(super) fn http_text_of(&self, relative: &Path) -> Option<String> {
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.editable() && tab.relative == relative)
        {
            return Some(tab.text.clone());
        }
        let root = self.workspace.as_ref()?.root();
        std::fs::read_to_string(root.join(relative)).ok()
    }

    /// The cookie jar of the project.
    pub(crate) fn http_jar(&self) -> Option<(Arc<cookies::Jar>, PathBuf)> {
        let root = self.workspace.as_ref()?.root();
        let path = cookies::path(root);
        let mut slot = self.http.jar.borrow_mut();
        let jar = slot.get_or_insert_with(|| Arc::new(cookies::Jar::load(&path)));
        Some((Arc::clone(jar), path))
    }

    /// Forgets every cookie of the project.
    pub(crate) fn clear_http_cookies(&mut self, _: &str) {
        if let Some((jar, path)) = self.http_jar() {
            let count = jar.len();
            jar.clear();
            self.status = match jar.save(&path) {
                Ok(()) => t!("http.cookies.cleared", count = count).into_owned(),
                Err(error) => t!("http.cookies.failed", error = error).into_owned(),
            };
        }
    }

    /// The proxy of the settings, with its password from the credential store.
    fn http_proxy(&self) -> Proxy {
        let settings = &self.preferences.http;
        let mut proxy = Proxy {
            mode: settings.proxy_mode,
            host: settings.proxy_host.clone(),
            port: settings.proxy_port,
            user: settings.proxy_user.clone(),
            password: String::new(),
        };
        if !proxy.user.is_empty()
            && let Ok(entry) = crate::credentials::entry(SERVICE, "proxy")
            && let Ok(password) = entry.get_password()
        {
            proxy.password = password;
        }
        proxy
    }

    fn http_transport(&self, file: &Path, selected: Option<&str>) -> Transport {
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
        let ssl = root.as_ref().map_or_else(Default::default, |root| {
            let directory = root.join(file);
            let directory = directory.parent().unwrap_or(root);
            super::network::Ssl::read(directory, root, selected)
        });
        Transport {
            client: Some(self.http_host.client()),
            network: Network {
                proxy: self.http_proxy(),
                ssl,
            },
            jar: self.http_jar(),
            spool: root.map(|root| {
                root.join(neruvik::DATA_DIR)
                    .join(super::body_file::SPOOL_DIR)
            }),
        }
    }

    /// Sends the request under `line`, or runs what the `run` line there says.
    pub(super) fn start_http(&mut self, line: usize, selected: Option<&str>, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        let file = tab.relative.clone();
        let step = plan::items(&tab.text)
            .into_iter()
            .find_map(|item| match item {
                Item::Run(run) if run.line == line => {
                    Some(step_for_run(&file, &run, &BTreeMap::new()))
                }
                _ => None,
            });
        let (step, multi) = match step {
            Some(step) => (step, true),
            None => (
                Step {
                    file: file.clone(),
                    kind: Kind::Request(line),
                    overrides: BTreeMap::new(),
                    expanded: false,
                },
                false,
            ),
        };
        self.begin_http_run(&file, vec![step], multi, selected, ctx);
    }

    /// Runs every request of the active `.http` file, in the order of the file.
    pub(crate) fn run_all_http(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if !super::is_http_file(&tab.relative) {
            return;
        }
        if self.http.job.is_some() {
            self.tell_if_streaming();
            return;
        }
        match self.http.choice(&tab.relative) {
            Choice::Ask => self.http.asking_all = true,
            choice => self.run_all_http_in(choice.name(), ctx),
        }
    }

    /// Runs every request of the active `.http` file in the environment `selected`.
    pub(super) fn run_all_http_in(&mut self, selected: Option<&str>, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        let file = tab.relative.clone();
        let step = Step {
            file: file.clone(),
            kind: Kind::File,
            overrides: BTreeMap::new(),
            expanded: false,
        };
        self.begin_http_run(&file, vec![step], true, selected, ctx);
    }

    /// Whether a step runs a script, found in the text of its file.
    fn steps_have_scripts(&self, steps: &[Step]) -> bool {
        steps.iter().any(|step| {
            let Some(text) = self.http_text_of(&step.file) else {
                return false;
            };
            let has = |line: usize| {
                super::resolve::scripts_at(&text, line)
                    .is_some_and(|found| !found.pre.is_empty() || !found.post.is_empty())
            };
            match &step.kind {
                Kind::Request(line) => has(*line),
                Kind::File => super::request_lines(&text).into_iter().any(has),
                Kind::Named(_) => false,
            }
        })
    }

    pub(super) fn begin_http_run(
        &mut self,
        file: &Path,
        steps: Vec<Step>,
        multi: bool,
        selected: Option<&str>,
        ctx: &Context,
    ) {
        if self.http.job.is_some() {
            self.tell_if_streaming();
            return;
        }
        let trusted = self
            .workspace
            .as_ref()
            .is_none_or(|workspace| workspace.trust.http_scripts);
        if !trusted && self.steps_have_scripts(&steps) {
            // Asked before anything is sent; the answer starts the run again.
            self.http.trust_ask = Some(TrustAsk {
                file: file.to_owned(),
                steps,
                multi,
                selected: selected.map(str::to_owned),
            });
            return;
        }
        let title = file.display().to_string();
        let batch = Batch::new(title, steps, multi, selected.map(str::to_owned));
        self.http.batch = Some(batch);
        self.http.notes.clear();
        self.http.sent = None;
        self.http.stream = None;
        self.http.socket = None;
        self.panels.show(Dock::Http);
        self.advance_http(ctx);
    }

    /// Takes the next step of the run that can be sent, and sends it; ends the run when
    /// there is none.
    pub(super) fn advance_http(&mut self, ctx: &Context) {
        let Some(mut batch) = self.http.batch.take() else {
            return;
        };
        while let Some(step) = batch.queue.pop_front() {
            batch.steps += 1;
            if batch.steps > MAX_STEPS {
                let error = t!("http.run.too_many", max = MAX_STEPS).into_owned();
                batch.fail(batch.title.clone(), error);
                batch.queue.clear();
                break;
            }
            if let Some(ready) = self.expand_step(&mut batch, step) {
                self.http.result = format!("{}\n{}", ready.name, t!("http.sending"));
                self.send_ready(ready, &batch, ctx);
                self.http.batch = Some(batch);
                return;
            }
        }
        batch.finish();
        // A single request is shown as the response itself.
        let single = !batch.multi && batch.rows.len() <= 1;
        let message = batch.rows.first().and_then(|row| match &row.state {
            State::Failed(error) if row.text.is_empty() => Some(error.clone()),
            _ => None,
        });
        if single {
            if let Some(error) = message {
                self.http.result = format!("{}\n{error}", batch.title);
            }
            self.http.batch = None;
        } else {
            self.http.batch = Some(batch);
        }
    }

    /// Turns a step into a request that can be sent, or into more steps in front of the queue
    /// or into a failed row. Only a request is returned.
    fn expand_step(&self, batch: &mut Batch, step: Step) -> Option<Ready> {
        match step.kind.clone() {
            Kind::File => {
                let Some(text) = self.http_text_of(&step.file) else {
                    let error = t!("http.run.no_file", path = step.file.display()).into_owned();
                    batch.fail(step.file.display().to_string(), error);
                    return None;
                };
                let steps: Vec<Step> = plan::items(&text)
                    .into_iter()
                    .map(|item| match item {
                        Item::Request { line, .. } => Step {
                            file: step.file.clone(),
                            kind: Kind::Request(line),
                            overrides: step.overrides.clone(),
                            expanded: false,
                        },
                        Item::Run(run) => step_for_run(&step.file, &run, &step.overrides),
                    })
                    .collect();
                for next in steps.into_iter().rev() {
                    batch.queue.push_front(next);
                }
                None
            }
            Kind::Named(name) => {
                match self.find_named(&step.file, &name) {
                    Some((file, line)) => batch.queue.push_front(Step {
                        file,
                        kind: Kind::Request(line),
                        overrides: step.overrides,
                        expanded: false,
                    }),
                    None => batch.fail(
                        format!("#{name}"),
                        t!("http.run.no_request", name = name).into_owned(),
                    ),
                }
                None
            }
            Kind::Request(line) => self.expand_request(batch, step, line),
        }
    }

    /// The file and line of the request `name`: in `file`, then in the files it imports.
    fn find_named(&self, file: &Path, name: &str) -> Option<(PathBuf, usize)> {
        let text = self.http_text_of(file)?;
        if let Some(line) = plan::named(&text, name) {
            return Some((file.to_path_buf(), line));
        }
        plan::imports(&text).into_iter().find_map(|path| {
            let imported = sibling(file, &path);
            let line = plan::named(&self.http_text_of(&imported)?, name)?;
            Some((imported, line))
        })
    }

    fn expand_request(&self, batch: &mut Batch, step: Step, line: usize) -> Option<Ready> {
        let selected = batch.environment.clone();
        let label = || format!("{}:{}", step.file.display(), line + 1);
        let Some(text) = self.http_text_of(&step.file) else {
            let error = t!("http.run.no_file", path = step.file.display()).into_owned();
            batch.fail(step.file.display().to_string(), error);
            return None;
        };
        if batch.skip_live(&text, line) {
            return None;
        }
        if !step.expanded
            && let Some(each) = plan::foreach(&text, line)
        {
            let loaded = self.http_environment_at(&step.file, selected.as_deref());
            let scope = Scope::new(&text, &self.http.captured, &loaded.environment)
                .with_overrides(step.overrides.clone());
            let source = if each.source.contains("{{") {
                substitute(&each.source, &scope, &mut Vec::new())
            } else {
                Ok(scope
                    .get(&each.source)
                    .map_or_else(|| each.source.clone(), |value| value.text))
            };
            let list = match source {
                Ok(text) => plan::elements(&text),
                Err(error) => {
                    batch.fail(label(), error);
                    return None;
                }
            };
            if list.is_empty() {
                batch.fail(
                    label(),
                    t!("http.run.empty_list", name = each.variable).into_owned(),
                );
                return None;
            }
            batch.multi = true;
            for (index, element) in list.into_iter().enumerate().rev() {
                let mut overrides = step.overrides.clone();
                overrides.insert(each.variable.clone(), element);
                overrides.insert(plan::INDEX.to_owned(), index.to_string());
                batch.queue.push_front(Step {
                    overrides,
                    expanded: true,
                    ..step.clone()
                });
            }
            return None;
        }
        let mut scripts = Scripts::default();
        let mut name = String::new();
        if let Some(found) = scripts_at(&text, line) {
            if let Some(error) = found.errors.first() {
                batch.fail(label(), error.clone());
                return None;
            }
            name = found.name;
            scripts.pre = found.pre;
            scripts.post = found.post;
            scripts.tokens = found.tokens;
        }
        if step.expanded
            && let Some(each) = plan::foreach(&text, line)
        {
            scripts.iteration = Some(Iteration {
                value: step
                    .overrides
                    .get(&each.variable)
                    .cloned()
                    .unwrap_or_default(),
                variable: each.variable,
                index: step
                    .overrides
                    .get(plan::INDEX)
                    .and_then(|index| index.parse().ok())
                    .unwrap_or_default(),
            });
        }
        *self.http.loaded.borrow_mut() = None;
        let loaded = self.http_environment_at(&step.file, selected.as_deref());
        let deferred = Deferred {
            text: text.clone(),
            line,
            overrides: step.overrides.clone(),
            selected: selected.clone(),
            environment: loaded.environment.clone(),
            captured: self.http.captured.clone(),
        };
        // A request that needs a script or a token first is built in the sending thread.
        let request = if scripts.first() {
            if name.is_empty() {
                name = label();
            }
            None
        } else {
            match self.http_request_in(&step.file, &text, line, selected.as_deref(), step.overrides)
            {
                Ok((built, request)) => {
                    name = built;
                    Some(request)
                }
                Err(error) => {
                    batch.fail(label(), error);
                    return None;
                }
            }
        };
        Some(Ready {
            name,
            label: label(),
            request,
            deferred,
            scripts,
            file: step.file,
            selected,
        })
    }

    fn send_ready(&mut self, ready: Ready, batch: &Batch, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let directory = root.join(&ready.file);
        let directory = directory
            .parent()
            .map_or_else(|| root.clone(), PathBuf::from);
        let transport = self.http_transport(&ready.file, ready.selected.as_deref());
        let limit = self.preferences.http.retention();
        let limits = self.preferences.http.script_limits();
        let kit = self.http_auth_kit(ready.selected.as_deref(), ctx);
        let trusted = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.trust.http_scripts);
        // A stream is followed only when it is the one request that was sent; in a run it is
        // closed as soon as it is recognised.
        let (handle, link) = if batch.multi {
            (None, None)
        } else {
            let wake = ctx.clone();
            let (handle, link) = live::channel(move || wake.request_repaint());
            (Some(handle), Some(link))
        };
        self.http.live = handle;
        self.http.stream = None;
        self.http.socket = None;
        self.http.socket_origin = Some(super::socket_view::Origin {
            file: ready.file.clone(),
            line: ready.deferred.line,
            selected: ready.selected.clone(),
        });
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let finished = send_one(
                ready,
                &root,
                &directory,
                &transport,
                (limit, limits, kit, trusted),
                link,
            );
            let _ = tx.send(finished);
            ctx.request_repaint();
        });
        self.http.job = Some(rx);
    }

    /// Adds the finished request to the results, then goes on or ends the run.
    pub(super) fn finish_http_request(&mut self, finished: Finished, ctx: &Context) {
        self.http.past.expire();
        self.refresh_http_history();
        let Some(batch) = self.http.batch.as_mut() else {
            return;
        };
        let meta = &finished.meta;
        let (state, text) = match &finished.result {
            Ok(_) if meta.skipped => (State::Skipped, String::new()),
            Ok(response) => (
                State::Done {
                    status: meta.status.unwrap_or_default(),
                    elapsed_ms: meta.elapsed_ms,
                },
                format!("{}\n{response}", finished.name),
            ),
            Err(error) => (State::Failed(error.clone()), String::new()),
        };
        batch.skipped_live |= meta.skipped;
        let transport_error = matches!(state, State::Failed(_)) && !finished.refused;
        batch.rows.push(Row {
            name: finished.name,
            method: match meta.protocol {
                super::Protocol::GraphQl => "GQL".to_owned(),
                super::Protocol::Sse => "SSE".to_owned(),
                super::Protocol::WebSocket => "WS".to_owned(),
                super::Protocol::Http => meta.method.clone(),
            },
            target: short_target(&meta.url),
            state,
            text,
            notes: finished.notes,
            captured: finished
                .captured
                .into_iter()
                .map(|(name, _)| name)
                .collect(),
            scripts: finished.effects.runs,
            auth: finished.effects.auth,
            protocol: meta.protocol,
            body: finished.body,
            sent: finished.sent,
        });
        if transport_error {
            let error = match &batch.rows.last().map(|row| &row.state) {
                Some(State::Failed(error)) => error.clone(),
                _ => String::new(),
            };
            batch.stopped = Some(error);
            self.skip_rest();
        } else {
            self.advance_http(ctx);
        }
    }

    /// Lists what the run did not get to as skipped, and ends it.
    fn skip_rest(&mut self) {
        let Some(mut batch) = self.http.batch.take() else {
            return;
        };
        let mut work: VecDeque<Step> = std::mem::take(&mut batch.queue);
        let mut seen = 0;
        while let Some(step) = work.pop_front() {
            seen += 1;
            if seen > MAX_STEPS {
                break;
            }
            let Some(text) = self.http_text_of(&step.file) else {
                continue;
            };
            match step.kind {
                Kind::File => {
                    for item in plan::items(&text).into_iter().rev() {
                        work.push_front(match item {
                            Item::Request { line, .. } => Step {
                                kind: Kind::Request(line),
                                ..step.clone()
                            },
                            Item::Run(run) => step_for_run(&step.file, &run, &step.overrides),
                        });
                    }
                }
                Kind::Named(name) => {
                    if let Some((file, line)) = self.find_named(&step.file, &name) {
                        work.push_front(Step {
                            file,
                            kind: Kind::Request(line),
                            ..step
                        });
                    }
                }
                Kind::Request(line) => {
                    let found = summaries(&text).into_iter().find(|s| s.line == line);
                    if let Some(found) = found {
                        batch.skip(found.name, found.method, &found.target);
                    }
                }
            }
        }
        batch.finish();
        self.http.batch = Some(batch);
    }

    /// The results of a run, as the dock shows them.
    pub(crate) fn http_batch_view(&mut self, ui: &mut Ui) {
        let Some(batch) = self.http.batch.as_mut() else {
            return;
        };
        if let Some(open) = batch.opened.filter(|open| *open < batch.rows.len()) {
            let back = ui
                .horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.add(
                        ActionButton::quiet(t!("http.run.results"))
                            .toolbar()
                            .icon(MenuIcon::ArrowLeft),
                    )
                    .clicked()
                })
                .inner;
            if back {
                batch.opened = None;
                batch.shown = None;
            } else if batch.shown != Some(open) {
                // The row's data is copied when it is opened, not on every frame.
                let row = &batch.rows[open];
                let scripts = row.scripts.clone();
                self.http.result = row.text.clone();
                self.http.response = super::response_body::Shown::new(row.body.clone());
                let protocol = row.protocol;
                self.http.notes = row.notes.clone();
                self.http.sent.clone_from(&row.sent);
                self.http.tab =
                    super::script_view::failed_tab(&scripts).unwrap_or(super::tabs::Tab::Response);
                self.http.scripts = scripts;
                self.http.auth = row.auth.clone();
                batch.shown = Some(open);
                self.http.show_protocol(protocol);
            }
            self.http_single_response(ui);
            return;
        }
        let mut open = None;
        batch_header(ui, batch);
        if batch.skipped_live {
            egui::Panel::bottom("http-run-live-note")
                .resizable(false)
                .frame(Frame::new().inner_margin(egui::Margin::symmetric(16, 8)))
                .show(ui, |ui| {
                    let note = RichText::new(t!("http.run.live_skipped")).size(text::SMALL);
                    ui.label(note.color(pal().muted));
                });
        }
        egui::ScrollArea::vertical()
            .id_salt("http-run-rows")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, row) in batch.rows.iter().enumerate() {
                    if row_view(ui, row) {
                        open = Some(index);
                    }
                }
                if batch.stopped.is_some() {
                    ui.add_space(8.0);
                    let note = t!("http.run.stopped");
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(RichText::new(note).size(text::SMALL).color(pal().muted));
                    });
                }
            });
        if open.is_some() {
            batch.opened = open.filter(|index| !batch.rows[*index].text.is_empty());
            batch.shown = None;
        }
    }
}

/// A request that is ready to be sent.
pub(super) struct Ready {
    name: String,
    /// `file:line`, which names the request in the results when it never got a name.
    label: String,
    /// The request, when it was built already.
    request: Option<Request>,
    deferred: Deferred,
    scripts: Scripts,
    file: PathBuf,
    selected: Option<String>,
}

/// Builds the request when scripts come first, sends it and runs the scripts after it, all
/// in the thread that was started for the request.
fn send_one(
    ready: Ready,
    root: &Path,
    directory: &Path,
    transport: &Transport,
    (limit, limits, kit, trusted): (super::har::Retention, Limits, oauth::Kit, bool),
    live: Option<live::Link>,
) -> Finished {
    let Ready {
        name,
        label,
        request,
        deferred,
        scripts,
        file,
        ..
    } = ready;
    let mut effects = Effects::default();
    let paths = (file.as_path(), root, directory);
    let built = pipeline::build(
        name,
        request,
        deferred,
        &scripts,
        paths,
        (limits, &kit, trusted),
        &mut effects,
    );
    let (name, outcome) = match built {
        Ok(built) => {
            let stage = Stage {
                file,
                post: scripts.post,
                session: built.session,
                effects,
                live,
            };
            let outcome = run(&built.request, root, directory, transport, limit, stage);
            (built.name, outcome)
        }
        Err(refused) => (
            label,
            Outcome {
                result: Err(refused.error),
                captured: Vec::new(),
                notes: Vec::new(),
                meta: Meta::default(),
                effects,
                refused: true,
                sent: None,
                history: None,
                body: None,
            },
        ),
    };
    Finished {
        name,
        result: outcome.result,
        captured: outcome.captured,
        notes: outcome.notes,
        meta: outcome.meta,
        effects: outcome.effects,
        refused: outcome.refused,
        sent: outcome.sent,
        history: outcome.history,
        body: outcome.body,
    }
}

fn status_color(state: &State) -> Color32 {
    match state {
        State::Done {
            status: 200..=299, ..
        } => pal().green,
        State::Done { status: 500.., .. } | State::Failed(_) => pal().error,
        State::Done { .. } => pal().amber,
        State::Skipped => pal().muted,
    }
}

fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => pal().blue,
        "POST" => pal().green,
        "DELETE" => pal().error,
        "PUT" | "PATCH" => pal().amber,
        _ => pal().purple,
    }
}

/// `Ran 3 of 4 requests · 1 error · requests.http · 1.4 s`.
fn batch_header(ui: &mut Ui, batch: &Batch) {
    let total = batch.rows.len() + batch.queue.len();
    let line = Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if !batch.finished() {
                    ui.spinner();
                }
                let title = t!("http.run.title", done = batch.sent(), total = total);
                ui.label(RichText::new(title).strong().size(text::SMALL));
                let errors = batch.errors();
                let mut facts = Vec::new();
                if errors > 0 {
                    facts.push((crate::i18n::plural("http.run.errors", errors), pal().error));
                }
                let skipped = batch.rows.len() - batch.sent();
                if skipped > 0 {
                    let text = crate::i18n::plural("http.run.skipped_count", skipped);
                    facts.push((text, pal().amber));
                }
                facts.push((batch.title.clone(), pal().muted));
                let elapsed = batch.elapsed.unwrap_or_else(|| batch.started.elapsed());
                facts.push((format!("{:.1} s", elapsed.as_secs_f32()), pal().muted));
                for (text, color) in facts {
                    ui.label(RichText::new("·").size(text::SMALL).color(pal().muted));
                    ui.label(RichText::new(text).size(text::SMALL).color(color));
                }
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(t!("http.run.results"))
                        .strong()
                        .size(text::SMALL),
                );
                ui.label(
                    RichText::new(batch.rows.len().to_string())
                        .size(text::SMALL)
                        .color(pal().muted),
                );
            });
        });
    crate::chrome::bottom_border(ui, line.response.rect, pal().soft_line);
}

/// One result; whether it was clicked.
fn row_view(ui: &mut Ui, row: &Row) -> bool {
    let failed = matches!(row.state, State::Failed(_));
    let height = if failed && !row.method.is_empty() {
        row::TALL
    } else {
        row::NORMAL
    };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let clickable = !row.text.is_empty();
    // What a screen reader says and a QA scenario clicks: `SSE Events`.
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            clickable,
            format!("{} {}", row.method, row.name),
        )
    });
    if clickable {
        ListRow::new().surface(ui, &response);
    }
    let painter = ui.painter();
    let width = rect.width();
    let mid = rect.top()
        + if height > row::NORMAL {
            14.0
        } else {
            height / 2.0
        };
    let cell = |x: f32, text: &str, font: egui::FontId, color: Color32| {
        let at = egui::pos2(rect.left() + x, mid);
        painter.text(at, egui::Align2::LEFT_CENTER, text, font, color);
    };
    let skipped = row.state == State::Skipped;
    let (icon, color) = match &row.state {
        State::Done { status: 500.., .. } | State::Failed(_) => ("✕", pal().error),
        State::Done {
            status: 400..=499, ..
        } => ("!", pal().amber),
        State::Done { .. } => ("✓", pal().green),
        State::Skipped => ("—", pal().muted),
    };
    let proportional = egui::FontId::proportional(text::SMALL);
    cell(16.0, icon, proportional.clone(), color);
    let method = if skipped {
        pal().muted
    } else {
        method_color(&row.method)
    };
    cell(
        50.0,
        &row.method,
        egui::FontId::monospace(text::CAPTION),
        method,
    );
    let name = if skipped { pal().muted } else { pal().ink };
    cell(110.0, &row.name, proportional.clone(), name);
    cell(
        width * 0.33,
        &row.target,
        egui::FontId::monospace(text::SMALL),
        pal().muted,
    );
    let (status, time) = match &row.state {
        State::Done { status, elapsed_ms } => (status_text(*status), format!("{elapsed_ms} ms")),
        State::Failed(_) => (t!("http.run.error").into_owned(), "—".to_owned()),
        State::Skipped => (t!("http.run.skipped").into_owned(), "—".to_owned()),
    };
    cell(
        width * 0.66,
        &status,
        proportional.clone(),
        status_color(&row.state),
    );
    cell(width * 0.77, &time, proportional, pal().muted);
    if !row.captured.is_empty() {
        let note = t!("http.run.captured", names = row.captured.join(", "));
        painter.text(
            egui::pos2(rect.right() - 16.0, mid),
            egui::Align2::RIGHT_CENTER,
            note,
            egui::FontId::proportional(text::SMALL),
            pal().muted,
        );
    }
    if let State::Failed(error) = &row.state {
        let at = egui::pos2(rect.left() + 110.0, rect.top() + 31.0);
        let font = egui::FontId::proportional(text::SMALL);
        let first = error.lines().next().unwrap_or("");
        painter.text(at, egui::Align2::LEFT_CENTER, first, font, pal().error);
    }
    painter.hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, pal().soft_line),
    );
    clickable && response.clicked()
}

/// `200 OK`; a long reason phrase is left out, so that the text stays in its column.
fn status_text(status: u16) -> String {
    let reason = reason(status);
    if reason.chars().count() <= 14 {
        format!("{status} {reason}").trim_end().to_owned()
    } else {
        status.to_string()
    }
}

/// The reason phrase of a status code.
fn reason(status: u16) -> String {
    reqwest::StatusCode::from_u16(status)
        .ok()
        .and_then(|code| code.canonical_reason())
        .unwrap_or_default()
        .to_owned()
}

impl App {
    /// Keeps the proxy password in the system keychain when the person asked to save it, and
    /// forgets it afterwards.
    pub(crate) fn save_proxy_password(&mut self, password: &mut String, save: bool) {
        if !save || password.is_empty() {
            return;
        }
        self.status = match crate::credentials::entry(SERVICE, "proxy")
            .and_then(|entry| entry.set_password(password).map_err(|e| e.to_string()))
        {
            Ok(()) => t!("prefs.http.proxy.saved").into_owned(),
            Err(error) => t!("http.secret.failed", error = error).into_owned(),
        };
        password.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{self, Read as _, Write as _},
        net::TcpListener,
    };

    /// Answers each connection with the next canned reply and returns the requests it saw.
    fn serve(replies: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().expect("a connection");
                let mut buffer = [0_u8; 8192];
                let read = stream.read(&mut buffer).expect("a request");
                seen.push(String::from_utf8_lossy(&buffer[..read]).into_owned());
                stream.write_all(reply.as_bytes()).expect("a reply");
            }
            seen
        });
        (port, handle)
    }

    fn reply(extra: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn app_in(root: &Path, file: &str) -> (App, Context) {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.preferences_path = None;
        app.open_project(root, &ctx);
        if let Some(workspace) = app.workspace.as_mut() {
            workspace.trust.http_scripts = true;
        }
        app.open_tab(Path::new(file));
        (app, ctx)
    }

    fn wait(app: &mut App, ctx: &Context) {
        for _ in 0..1000 {
            app.poll_http(ctx);
            if app.http.job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the run did not finish: {}", app.http.result);
    }

    #[test]
    fn run_all_sends_every_request_with_the_cookie_the_upload_and_each_list_element()
    -> io::Result<()> {
        let (port, server) = serve(vec![
            reply("Set-Cookie: sid=abc; Path=/\r\n", "{}"),
            reply("", "{}"),
            reply("", "{}"),
            reply("", "{}"),
            reply("", "{}"),
        ]);
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::write(root.join("note.txt"), "file content")?;
        let text = [
            format!("@host = http://127.0.0.1:{port}"),
            "@ids = [\"a\", \"b\"]".to_owned(),
            String::new(),
            "### Login".to_owned(),
            "POST {{host}}/login".to_owned(),
            String::new(),
            "### Me".to_owned(),
            "GET {{host}}/me".to_owned(),
            String::new(),
            "### Upload".to_owned(),
            "POST {{host}}/upload".to_owned(),
            "Content-Type: multipart/form-data; boundary=WebAppBoundary".to_owned(),
            String::new(),
            "--WebAppBoundary".to_owned(),
            "Content-Disposition: form-data; name=\"title\"".to_owned(),
            String::new(),
            "Hello".to_owned(),
            "--WebAppBoundary".to_owned(),
            "Content-Disposition: form-data; name=\"note\"; filename=\"note.txt\"".to_owned(),
            String::new(),
            "< ./note.txt".to_owned(),
            "--WebAppBoundary--".to_owned(),
            String::new(),
            "### Each".to_owned(),
            "# @foreach id in {{ids}}".to_owned(),
            "GET {{host}}/items/{{id}}?position={{$index}}".to_owned(),
        ]
        .join("\n");
        fs::write(root.join("api.http"), text)?;
        let (mut app, ctx) = app_in(root, "api.http");
        app.run_all_http(&ctx);
        wait(&mut app, &ctx);
        let batch = app.http.batch.as_ref().expect("the results of the run");
        let names: Vec<&str> = batch.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(
            names,
            ["Login", "Me", "Upload", "Each", "Each"],
            "{:?}",
            batch.rows
        );
        assert!(batch.finished() && batch.multi);
        let seen = server.join().expect("the server finished");
        assert!(
            !seen[0].to_ascii_lowercase().contains("cookie:"),
            "{}",
            seen[0]
        );
        assert!(seen[1].contains("sid=abc"), "{}", seen[1]);
        assert!(seen[2].contains("filename=\"note.txt\""), "{}", seen[2]);
        assert!(seen[2].contains("file content"), "{}", seen[2]);
        assert!(
            seen[3].starts_with("GET /items/a?position=0"),
            "{}",
            seen[3]
        );
        assert!(
            seen[4].starts_with("GET /items/b?position=1"),
            "{}",
            seen[4]
        );
        let jar = fs::read_to_string(root.join(".neruvik/http/cookies.json"))?;
        assert!(jar.contains("sid"), "{jar}");
        let history = root.join(".neruvik/http/history");
        assert_eq!(super::super::har::files(&history).len(), 5);
        Ok(())
    }

    #[test]
    fn a_run_stops_at_the_first_connection_error_and_lists_the_rest_as_skipped() -> io::Result<()> {
        let (port, server) = serve(vec![reply("", "{}")]);
        // Nothing listens on the second port: the connection is refused.
        let closed = {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.local_addr()?.port()
        };
        let project = tempfile::tempdir()?;
        let text = format!(
            "### One\nGET http://127.0.0.1:{port}/one\n\n### Two\nGET http://127.0.0.1:{closed}/two\n\n### Three\nGET http://127.0.0.1:{port}/three\n"
        );
        fs::write(project.path().join("api.http"), text)?;
        let (mut app, ctx) = app_in(project.path(), "api.http");
        app.run_all_http(&ctx);
        wait(&mut app, &ctx);
        let rows = &app.http.batch.as_ref().expect("results").rows;
        assert!(matches!(rows[0].state, State::Done { status: 200, .. }));
        assert!(
            matches!(rows[1].state, State::Failed(_)),
            "{:?}",
            rows[1].state
        );
        assert_eq!(rows[2].state, State::Skipped);
        assert_eq!(rows[2].name, "Three");
        server.join().expect("the server finished");
        Ok(())
    }

    #[test]
    fn run_lines_run_another_file_and_named_requests_with_overrides() -> io::Result<()> {
        let (port, server) = serve(vec![reply("", "{}"), reply("", "{}"), reply("", "{}")]);
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::create_dir_all(root.join("lib"))?;
        fs::write(
            root.join("lib/auth.http"),
            "@host = http://nowhere.invalid\n\n### Login\nPOST {{host}}/login?user={{user}}\n",
        )?;
        fs::write(
            root.join("other.http"),
            format!("### Ping\nGET http://127.0.0.1:{port}/ping\n"),
        )?;
        let text = format!(
            "import ./lib/auth.http\n\n### Other file\nrun ./other.http\n\n### Login\nrun #Login (@host=http://127.0.0.1:{port}, @user=ada)\n\n### Last\nGET http://127.0.0.1:{port}/last\n"
        );
        fs::write(root.join("main.http"), text)?;
        let (mut app, ctx) = app_in(root, "main.http");
        app.run_all_http(&ctx);
        wait(&mut app, &ctx);
        let rows = &app.http.batch.as_ref().expect("results").rows;
        assert_eq!(rows.len(), 3, "{rows:?}");
        let seen = server.join().expect("the server finished");
        assert!(seen[0].starts_with("GET /ping"), "{}", seen[0]);
        assert!(seen[1].starts_with("POST /login?user=ada"), "{}", seen[1]);
        assert!(seen[2].starts_with("GET /last"), "{}", seen[2]);
        Ok(())
    }

    #[test]
    #[cfg(feature = "http-scripts")]
    fn a_script_logs_in_stores_the_token_and_tests_the_status_of_the_next_request() -> io::Result<()>
    {
        let (port, server) = serve(vec![reply("", "{\"token\": \"abc\"}"), reply("", "{}")]);
        let project = tempfile::tempdir()?;
        let text = format!(
            "@host = http://127.0.0.1:{port}\n\n### Login\n< {{% request.variables.set(\"user\", \"ada\") %}}\nPOST {{{{host}}}}/login\nContent-Type: application/json\n\n{{\"user\": \"{{{{user}}}}\"}}\n\n> {{%\n  client.global.set(\"token\", response.body.token)\n  client.test(\"Status 200\", () => client.assert(response.status === 200))\n  client.test(\"Zwraca token\", () => client.assert(response.body.nope))\n%}}\n\n### Me\nGET {{{{host}}}}/me\nAuthorization: Bearer {{{{token}}}}\n\n> {{%\n  client.test(\"Me is ok\", () => client.assert(response.status === 200))\n%}}\n"
        );
        fs::write(project.path().join("api.http"), text)?;
        let (mut app, ctx) = app_in(project.path(), "api.http");
        app.run_all_http(&ctx);
        wait(&mut app, &ctx);
        let seen = server.join().expect("the server finished");
        assert!(seen[0].contains("\"user\": \"ada\""), "{}", seen[0]);
        assert!(seen[1].contains("Bearer abc"), "{}", seen[1]);
        let rows = &app.http.batch.as_ref().expect("results").rows;
        assert_eq!(rows.len(), 2, "{rows:?}");
        let login = &rows[0].scripts;
        assert_eq!(login.len(), 2, "a pre-request script and a handler");
        assert_eq!(login[0].report.variables.set["user"], "ada");
        let tests = &login[1].report.tests;
        assert_eq!(
            (tests.len(), tests[0].passed, tests[1].passed),
            (2, true, false)
        );
        assert_eq!(tests[1].line, Some(13));
        assert_eq!(rows[0].captured, ["token"]);
        assert!(rows[1].scripts[0].report.tests[0].passed);
        assert_eq!(app.http.captured["token"].text, "abc");
        Ok(())
    }

    #[test]
    fn a_run_with_scripts_waits_for_trust_and_sends_nothing_until_it_is_given() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        fs::write(
            project.path().join("api.http"),
            "### One\nGET http://127.0.0.1:9/x\n\n> {% client.log(1) %}\n",
        )?;
        let (mut app, ctx) = app_in(project.path(), "api.http");
        app.workspace
            .as_mut()
            .expect("workspace")
            .trust
            .http_scripts = false;
        app.run_all_http(&ctx);
        assert!(app.http.trust_ask.is_some());
        assert!(app.http.batch.is_none() && app.http.job.is_none());
        Ok(())
    }

    #[test]
    #[cfg(feature = "http-scripts")]
    fn a_failing_or_endless_script_does_not_stop_the_run_and_a_failed_pre_script_skips_its_request()
    -> io::Result<()> {
        let (port, server) = serve(vec![reply("", "{}"), reply("", "{}"), reply("", "{}")]);
        let project = tempfile::tempdir()?;
        let text = format!(
            "@host = http://127.0.0.1:{port}\n\n### Broken handler\nGET {{{{host}}}}/one\n\n> {{%\n  client.global.set(\"a\", respons.body)\n%}}\n\n### Endless\nGET {{{{host}}}}/two\n\n> {{% while (true) {{}} %}}\n\n### Broken pre\n< {{% nothing() %}}\nGET {{{{host}}}}/never\n\n### Last\nGET {{{{host}}}}/three\n"
        );
        fs::write(project.path().join("api.http"), text)?;
        let (mut app, ctx) = app_in(project.path(), "api.http");
        app.workspace
            .as_mut()
            .expect("workspace")
            .trust
            .http_scripts = true;
        app.preferences.http.script_time_limit = 1;
        app.run_all_http(&ctx);
        wait(&mut app, &ctx);
        let rows = &app.http.batch.as_ref().expect("results").rows;
        assert_eq!(rows.len(), 4, "{rows:?}");
        let error = |row: &Row| row.scripts.iter().find_map(|run| run.report.error.clone());
        let broken = error(&rows[0]).expect("an error");
        assert_eq!(
            (broken.kind.as_str(), broken.line),
            ("ReferenceError", Some(7))
        );
        assert_eq!(
            error(&rows[1]).expect("an error").stop,
            Some(super::super::script::Stop::Time)
        );
        assert!(
            matches!(rows[2].state, State::Failed(_)),
            "{:?}",
            rows[2].state
        );
        assert!(matches!(rows[3].state, State::Done { status: 200, .. }));
        let seen = server.join().expect("the server finished");
        let paths: Vec<&str> = seen
            .iter()
            .filter_map(|text| text.split_whitespace().nth(1))
            .collect();
        assert_eq!(
            paths,
            ["/one", "/two", "/three"],
            "the request of the failed pre-script is not sent"
        );
        Ok(())
    }

    #[test]
    fn a_request_gets_its_token_from_the_environment_and_a_stale_one_is_refreshed_in_the_run()
    -> io::Result<()> {
        let token = |access: &str| {
            reply(
                "",
                &format!(
                    "{{\"access_token\": \"{access}\", \"expires_in\": 1, \"refresh_token\": \"r1\"}}"
                ),
            )
        };
        let (port, server) = serve(vec![
            token("tok-one-aaaa"),
            reply("", "{}"),
            token("tok-two-bbbb"),
            reply("", "{}"),
        ]);
        let project = tempfile::tempdir()?;
        let root = project.path();
        let environment = format!(
            "{{\"dev\": {{\"host\": \"http://127.0.0.1:{port}\", \"Security\": {{\"Auth\": {{\"api\": {{\"Grant Type\": \"Client Credentials\", \"Token URL\": \"http://127.0.0.1:{port}/oauth/token\", \"Client ID\": \"kern\", \"Client Secret\": \"{{{{secret}}}}\", \"Scope\": \"read\"}}}}}}, \"secret\": \"s3cret-value\"}}}}"
        );
        fs::write(root.join("http-client.env.json"), environment)?;
        fs::write(
            root.join("api.http"),
            "### One\nGET {{host}}/one\nAuthorization: Bearer {{$auth.token(\"api\")}}\n\n### Two\nGET {{host}}/two\nAuthorization: Bearer {{$auth.token(\"api\")}}\n",
        )?;
        let (mut app, ctx) = app_in(root, "api.http");
        app.http.tokens.store = Arc::new(oauth::Memory::default());
        app.http
            .choices
            .insert(PathBuf::from("api.http"), Choice::Named("dev".into()));
        app.run_all_http(&ctx);
        wait(&mut app, &ctx);
        let seen = server.join().expect("the server finished");
        assert!(seen[0].starts_with("POST /oauth/token"), "{}", seen[0]);
        assert!(
            seen[0].contains("grant_type=client_credentials"),
            "{}",
            seen[0]
        );
        assert!(seen[1].contains("Bearer tok-one-aaaa"), "{}", seen[1]);
        assert!(
            seen[2].contains("grant_type=refresh_token") && seen[2].contains("refresh_token=r1"),
            "{}",
            seen[2]
        );
        assert!(seen[3].contains("Bearer tok-two-bbbb"), "{}", seen[3]);
        let rows = &app.http.batch.as_ref().expect("results").rows;
        assert_eq!(rows.len(), 2, "{rows:?}");
        let used = &rows[1].auth[0];
        assert_eq!(used.name, "api");
        assert!(
            used.events
                .iter()
                .any(|event| event.title.contains("Refreshed")),
            "{:?}",
            used.events
        );
        let details: String = rows
            .iter()
            .flat_map(|row| row.auth.iter().flat_map(|used| &used.events))
            .map(|event| event.detail.clone())
            .collect();
        assert!(!details.contains("s3cret-value"), "{details}");
        let history = super::super::har::files(&root.join(".neruvik/http/history"))
            .iter()
            .map(|path| fs::read_to_string(path).unwrap_or_default())
            .collect::<String>();
        assert!(!history.is_empty(), "the history has an entry");
        assert!(
            !history.contains("tok-one-aaaa") && !history.contains("tok-two-bbbb"),
            "tokens stay out of the history: {history}"
        );
        Ok(())
    }

    #[test]
    fn a_request_whose_token_cannot_be_got_is_not_sent_and_says_why() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::write(
            root.join("api.http"),
            "### One\nGET http://127.0.0.1:9/one\nAuthorization: Bearer {{$auth.token(\"missing\")}}\n",
        )?;
        let (mut app, ctx) = app_in(root, "api.http");
        app.start_http(0, None, &ctx);
        wait(&mut app, &ctx);
        assert!(app.http.result.contains("missing"), "{}", app.http.result);
        Ok(())
    }

    #[test]
    fn a_graphql_request_reaches_the_server_as_json_and_is_kept_as_graphql_in_the_history()
    -> io::Result<()> {
        let errors =
            r#"{"data":{"project":null},"errors":[{"message":"Cannot read field owner"}]}"#;
        let (port, server) = serve(vec![reply("", errors)]);
        let dir = tempfile::tempdir()?;
        let text = format!(
            "GRAPHQL http://127.0.0.1:{port}/graphql\nAuthorization: Bearer t\n\nquery P($id: ID!) {{\n  project(id: $id) {{ name }}\n}}\n\n{{ \"id\": \"42\" }}\n"
        );
        fs::write(dir.path().join("api.http"), text)?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        app.start_http(0, None, &ctx);
        wait(&mut app, &ctx);
        let seen = server.join().expect("the server");
        let request = &seen[0];
        assert!(request.starts_with("POST /graphql HTTP/1.1"), "{request}");
        assert!(
            request
                .to_ascii_lowercase()
                .contains("content-type: application/json"),
            "{request}"
        );
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap_or_default())
                .map_err(io::Error::other)?;
        assert_eq!(body["variables"], serde_json::json!({"id": "42"}));
        assert!(
            body["query"]
                .as_str()
                .is_some_and(|q| q.contains("project(id: $id)"))
        );
        assert_eq!(app.http.protocol, super::super::Protocol::GraphQl);
        assert!(app.http.result.contains("HTTP 200"), "{}", app.http.result);
        let history = dir.path().join(".neruvik/http/history");
        let files = super::super::har::files(&history);
        let detail = super::super::history::read(&files[0]).expect("a HAR file");
        assert_eq!(detail.summary.label(), "GQL");
        assert!(
            detail
                .to_http()
                .starts_with("### GRAPHQL http://127.0.0.1:"),
            "{}",
            detail.to_http()
        );
        assert!(detail.to_http().contains("\nGRAPHQL http://127.0.0.1:"));
        assert!(
            detail.to_http().contains("{\"id\":\"42\"}"),
            "{}",
            detail.to_http()
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "http-scripts")]
    fn a_graphql_request_with_a_pre_request_script_is_built_the_same_way() -> io::Result<()> {
        let (port, server) = serve(vec![reply("", r#"{"data":{}}"#)]);
        let dir = tempfile::tempdir()?;
        let text = format!(
            "< {{% request.variables.set('id', '7') %}}\nGRAPHQL http://127.0.0.1:{port}/graphql\n\nquery {{ a }}\n\n{{ \"id\": \"{{{{id}}}}\" }}\n"
        );
        fs::write(dir.path().join("api.http"), text)?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        app.start_http(2, None, &ctx);
        wait(&mut app, &ctx);
        let seen = server.join().expect("the server");
        assert!(seen[0].starts_with("POST /graphql HTTP/1.1"), "{}", seen[0]);
        let body: serde_json::Value =
            serde_json::from_str(seen[0].split("\r\n\r\n").nth(1).unwrap_or_default())
                .map_err(io::Error::other)?;
        assert_eq!(body["variables"], serde_json::json!({"id": "7"}));
        Ok(())
    }

    #[test]
    fn a_response_is_saved_as_a_file_next_to_its_history_entry_and_the_view_knows_it()
    -> io::Result<()> {
        let (port, server) = serve(vec![reply("", "{\"id\": 42}")]);
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("api.http"),
            format!("### One\nGET http://127.0.0.1:{port}/one\n"),
        )?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        app.start_http(0, None, &ctx);
        wait(&mut app, &ctx);
        server.join().expect("the server");
        let history = dir.path().join(".neruvik/http/history");
        let files = super::super::har::files(&history);
        assert_eq!(files.len(), 1);
        let folder = files[0].parent().expect("a folder");
        assert_eq!(
            fs::read_to_string(folder.join("response.json"))?,
            "{\"id\": 42}"
        );
        assert!(folder.join("request.http").is_file());
        let info = app
            .http
            .response
            .info
            .clone()
            .expect("the file of the body");
        assert_eq!(info.kind, super::super::body_file::Kind::Text);
        assert!(!info.preview_only);
        assert_eq!(dir.path().join(&info.file), folder.join("response.json"));
        // Nothing is left in the spool folder.
        let spool = dir.path().join(".neruvik/http/spool");
        assert_eq!(fs::read_dir(spool).map_or(0, Iterator::count), 0);
        Ok(())
    }

    #[test]
    fn a_body_of_several_megabytes_is_collapsed_and_its_file_holds_all_of_it() -> io::Result<()> {
        let line = "{\"id\": 1, \"name\": \"alpha\"},\n";
        let body = line.repeat(5_000_000 / line.len());
        let (port, server) = serve(vec![reply("", &body)]);
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("api.http"),
            format!("### Big\nGET http://127.0.0.1:{port}/big\n"),
        )?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        app.start_http(0, None, &ctx);
        wait(&mut app, &ctx);
        server.join().expect("the server");
        let info = app
            .http
            .response
            .info
            .clone()
            .expect("the file of the body");
        assert!(info.preview_only);
        assert_eq!(info.size, body.len() as u64);
        assert_eq!(fs::read(dir.path().join(&info.file))?.len(), body.len());
        let parsed = super::super::view::parse(&app.http.result);
        assert!(parsed.body.len() <= super::super::body_file::PREVIEW_LIMIT);
        assert!(
            app.http.result.contains("4.8 MB"),
            "{}",
            &app.http.result[..80]
        );
        Ok(())
    }

    #[test]
    fn a_request_that_is_not_logged_keeps_its_body_in_a_folder_of_its_own() -> io::Result<()> {
        let (port, server) = serve(vec![reply("", "{\"a\": 1}"), reply("", "{\"b\": 2}")]);
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("api.http"),
            format!("### One\n# @no-log\nGET http://127.0.0.1:{port}/one\n"),
        )?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        for _ in 0..2 {
            app.start_http(1, None, &ctx);
            wait(&mut app, &ctx);
        }
        server.join().expect("the server");
        assert_eq!(
            super::super::har::files(&dir.path().join(".neruvik/http/history")).len(),
            0
        );
        let info = app
            .http
            .response
            .info
            .clone()
            .expect("the file of the body");
        assert!(
            info.file.starts_with(".neruvik/http/last"),
            "{:?}",
            info.file
        );
        // Only the last one stays.
        assert_eq!(
            fs::read_to_string(dir.path().join(&info.file))?,
            "{\"b\": 2}"
        );
        Ok(())
    }

    #[test]
    fn a_large_body_opens_its_start_in_a_scratch_tab_and_a_small_one_opens_its_file()
    -> io::Result<()> {
        let line = "{\"id\": 1, \"name\": \"alpha\"},\n";
        let body = line.repeat(1_000_000 / line.len());
        let (port, server) = serve(vec![reply("", &body), reply("", "{\"a\": 1}")]);
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("api.http"),
            format!("### One\nGET http://127.0.0.1:{port}/one\n"),
        )?;
        let (mut app, ctx) = app_in(dir.path(), "api.http");
        for _ in 0..2 {
            app.open_tab(Path::new("api.http"));
            app.start_http(0, None, &ctx);
            wait(&mut app, &ctx);
            let info = app
                .http
                .response
                .info
                .clone()
                .expect("the file of the body");
            app.open_response_file(&info);
            let tab = &app.tabs[app.active.expect("a tab")];
            if info.preview_only {
                assert!(app.status.contains("start of the body"), "{}", app.status);
                assert!(tab.text.len() as u64 <= crate::MAX_FILE);
                assert!(tab.text.ends_with("},\n"));
            } else {
                assert_eq!(tab.relative, info.file);
                assert_eq!(tab.text, "{\"a\": 1}");
            }
        }
        server.join().expect("the server");
        Ok(())
    }
}
