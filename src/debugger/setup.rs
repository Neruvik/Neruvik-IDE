//! The pages of debuggers in the settings of a project: what the plugin of each found, here or in
//! a run target, and what the person changes there.
//!
//! A plugin only names commands. They run here on a thread, and one that changes something runs
//! after the person has seen the file and its lines.

use super::plugins::{self, Found};
use crate::run_targets::{Cancel, Launcher, plugins::Plugins, this_system};
use crate::{App, Context, PathBuf, workspace};
use neruvik_plugin_api::debuggers::setup::{
    Change, FieldKind, Inside, Report, SETUP, SetupReply, SetupRequest,
};
use neruvik_plugin_api::targets::{Command, Outcome, Probe, ProbeResult};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// How often a plugin may ask for more before it answers.
const MAX_ROUNDS: usize = 8;
/// How long the page may take to come to the debugger. A framework can take some seconds for its
/// first page.
const PATIENCE: Duration = Duration::from_secs(20);

/// A page: the plugin and the debugger.
pub(crate) type Name = (String, String);

/// What a report is about. Another one makes it old.
#[derive(Clone, Debug, PartialEq)]
struct Subject {
    page: Name,
    target: Option<String>,
    port: Option<u16>,
    key: String,
    adapter: Vec<String>,
    asked: bool,
    locale: String,
}

/// The values of the fields while they are typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Draft {
    pub port: String,
    pub key: String,
    pub address: String,
    pub adapter: String,
}

impl Draft {
    pub(crate) fn text(&mut self, kind: FieldKind) -> &mut String {
        match kind {
            FieldKind::Port => &mut self.port,
            FieldKind::Key => &mut self.key,
            FieldKind::Address => &mut self.address,
            FieldKind::Adapter => &mut self.adapter,
        }
    }

    /// What is wrong with a field. An empty one has the value that it would have without it.
    pub(crate) fn problem(&self, kind: FieldKind) -> Option<String> {
        let wrong = match kind {
            FieldKind::Port => {
                let port = self.port.trim();
                !port.is_empty() && port.parse::<u16>().map_or(true, |port| port == 0)
            }
            FieldKind::Key => {
                let fits = |letter: char| letter.is_ascii_alphanumeric() || "._-".contains(letter);
                !self.key.trim().chars().all(fits)
            }
            FieldKind::Address => {
                let address = self.address.trim();
                let fits = |it: url::Url| matches!(it.scheme(), "http" | "https") && it.has_host();
                !address.is_empty() && !url::Url::parse(address).is_ok_and(fits)
            }
            FieldKind::Adapter => crate::runs::split_args(&self.adapter).is_err(),
        };
        wrong.then(|| {
            let message = match kind {
                FieldKind::Port => t!("debugger.setup.port.wrong"),
                FieldKind::Key => t!("debugger.setup.key.wrong"),
                FieldKind::Address => t!("debugger.setup.address.wrong"),
                FieldKind::Adapter => t!("debugger.setup.command.wrong"),
            };
            message.into_owned()
        })
    }
}

/// Work on a thread, which ends when nobody waits for it any more.
struct Work<T> {
    answer: Receiver<T>,
    cancel: Cancel,
}

impl<T> Drop for Work<T> {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

impl<T: Send + 'static> Work<T> {
    fn start(ctx: &Context, work: impl FnOnce(&Cancel) -> T + Send + 'static) -> Self {
        let (sender, answer) = mpsc::channel();
        let cancel = Cancel::default();
        let (seen, ctx, tools) = (cancel.clone(), ctx.clone(), workspace::tools_dir());
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let _ = sender.send(work(&seen));
            ctx.request_repaint();
        });
        Self { answer, cancel }
    }

    /// The answer, and whether it still can come.
    fn take(&self) -> (Option<T>, bool) {
        match self.answer.try_recv() {
            Ok(answer) => (Some(answer), false),
            Err(TryRecvError::Empty) => (None, true),
            Err(TryRecvError::Disconnected) => (None, false),
        }
    }
}

/// How far the writing of a file went.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Unwritten {
    /// The file is as it was.
    Write(String),
    /// The server still has the old settings.
    Restart(String),
}

/// The change that the person looks at.
pub(crate) struct Asking {
    pub change: Change,
    pub problem: Option<Unwritten>,
    writing: Option<Work<Result<(), Unwritten>>>,
}

impl Asking {
    pub(crate) fn is_writing(&self) -> bool {
        self.writing.is_some()
    }
}

/// How the check with the page goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Visit {
    #[default]
    Never,
    /// The port is not open yet.
    Opening,
    Waiting {
        since: Instant,
        met: (u64, u64),
    },
    Connected(String),
    Stranger(String),
    Nobody,
    Failed(String),
}

/// What the settings show about debuggers.
#[derive(Default)]
pub(crate) struct Pages {
    chosen: Option<Name>,
    /// The run target that is looked at. None is this computer.
    pub target: Option<String>,
    asked: bool,
    report: Option<(Subject, Result<Report, String>)>,
    work: Option<(Subject, Work<Result<Report, String>>)>,
    draft: Option<(Name, Draft)>,
    pub asking: Option<Asking>,
    pub visit: Visit,
}

impl Pages {
    pub(crate) fn report(&self) -> Option<&Result<Report, String>> {
        self.report.as_ref().map(|(_, report)| report)
    }

    pub(crate) fn is_checking(&self) -> bool {
        self.work.is_some()
    }

    /// Opens the page of a debugger.
    pub(crate) fn choose(&mut self, page: Name) {
        if self.chosen.as_ref() != Some(&page) {
            *self = Self {
                chosen: Some(page),
                ..Self::default()
            };
        }
    }

    /// Looks at another place. Choosing one is a wish to know about it.
    pub(crate) fn look_in(&mut self, target: Option<String>) {
        self.asked = target.is_some();
        self.target = target;
        self.report = None;
        self.work = None;
    }

    /// Checks again, also what only runs when the person wants it.
    pub(crate) fn check(&mut self) {
        self.asked = true;
        self.report = None;
        self.work = None;
    }

    /// Starts the question whether to write a file.
    pub(crate) fn ask_to_change(&mut self) {
        let report = self.report().and_then(|report| report.as_ref().ok());
        self.asking = report
            .and_then(|it| it.change.clone())
            .map(|change| Asking {
                change,
                problem: None,
                writing: None,
            });
    }

    pub(crate) fn has_page(&self, found: &Found) -> bool {
        self.chosen.as_ref() == Some(&name_of(found))
    }
}

pub(crate) fn name_of(found: &Found) -> Name {
    (found.plugin.clone(), found.debugger.id.clone())
}

/// Where commands run.
#[derive(Clone)]
enum Runner {
    Here(PathBuf),
    Target(Box<Launcher>, String),
}

impl Runner {
    fn run(&self, probes: &[Probe], cancel: &Cancel) -> Result<Vec<Outcome>, String> {
        match self {
            Self::Here(root) => {
                let results = plugins::run(probes, root, cancel);
                Ok(results.into_iter().map(|(_, outcome)| outcome).collect())
            }
            Self::Target(launcher, id) => {
                let host = launcher.host(cancel.clone());
                let outcomes = launcher.engine(&host, true).run_in(id, probes);
                outcomes.map_err(|failure| failure.to_string())
            }
        }
    }

    /// Runs a command that changes something. The reason is for the person.
    fn change(&self, command: &Command, cancel: &Cancel) -> Result<(), String> {
        let probe = Probe::new("change", command.clone());
        let outcome = self.run(&[probe], cancel)?.pop();
        match outcome {
            Some(Outcome::Exited { code: Some(0), .. }) => Ok(()),
            Some(Outcome::Exited { code, stderr, .. }) => {
                let said = stderr.trim();
                let code = || code.map_or_else(String::new, |code| code.to_string());
                Err(if said.is_empty() { code() } else { said.into() })
            }
            Some(Outcome::NotFound) => Err(t!("debugger.setup.not_found").into_owned()),
            Some(Outcome::Failed { message }) => Err(message),
            Some(Outcome::TimedOut) | None => Err(t!("debugger.setup.no_answer").into_owned()),
        }
    }
}

/// Asks the plugin about its debugger, and runs what it needs to know for that.
fn look(
    plugins: &Plugins,
    found: &Found,
    mut request: SetupRequest,
    runner: &Runner,
    cancel: &Cancel,
) -> Result<Report, String> {
    use crate::run_targets::plugins::Error;
    if let Runner::Target(launcher, id) = runner {
        let host = launcher.host(cancel.clone());
        let place = launcher.engine(&host, true).place_in(id);
        let place = place.map_err(|failure| failure.to_string())?;
        (request.root, request.os) = (place.root, place.os);
    }
    for _ in 0..MAX_ROUNDS {
        let reply: SetupReply = plugins
            .call(&found.plugin, SETUP, &request, cancel)
            .map_err(|error: Error| error.message(&found.name))?;
        if !reply.is_valid() {
            break;
        }
        let probes = match reply {
            SetupReply::Report(report) => return Ok(*report),
            SetupReply::Probes { probes } => probes,
        };
        let outcomes = runner.run(&probes, cancel)?;
        for (probe, outcome) in probes.into_iter().zip(outcomes) {
            request.results.retain(|result| result.id != probe.id);
            let id = probe.id;
            request.results.push(ProbeResult { id, outcome });
        }
        if cancel.is_set() {
            return Err(Error::Cancelled.message(&found.name));
        }
    }
    Err(Error::Crashed.message(&found.name))
}

impl App {
    /// The debugger whose page is shown: the chosen one, or the first.
    pub(crate) fn debugger_page(&self) -> Option<&Found> {
        let chosen = |found: &&Found| self.debugger.pages.has_page(found);
        let mut pages = self.debugger.known.with_pages();
        pages
            .find(chosen)
            .or_else(|| self.debugger.known.with_pages().next())
    }

    /// Opens the page of the debugger that waits for programs.
    pub(crate) fn open_debugger_page(&mut self) {
        if let Some(name) = self.listener().map(name_of) {
            self.debugger.pages.choose(name);
        }
        self.open_preferences(crate::preferences::Page::Debugger);
    }

    /// The values of the fields, as they are saved.
    fn saved_draft(&self, found: &Found) -> Draft {
        let Some(workspace) = &self.workspace else {
            return Draft::default();
        };
        let settings = &workspace.settings;
        let listens = found.debugger.listens.as_ref();
        let port = settings.debug_port.or(listens.map(|listens| listens.port));
        Draft {
            port: port.map_or_else(String::new, |port| port.to_string()),
            key: self.debug_key(),
            address: settings.debug_url.clone().unwrap_or_default(),
            adapter: crate::runs::command_line(&settings.adapter_of(&found.debugger.id)),
        }
    }

    /// The values of the fields as they are typed, and whether they are not saved yet.
    pub(crate) fn debugger_draft(&mut self, found: &Found) -> (&mut Draft, bool) {
        let (name, saved) = (name_of(found), self.saved_draft(found));
        let draft = &mut self.debugger.pages.draft;
        if draft.as_ref().is_none_or(|(page, _)| *page != name) {
            *draft = Some((name.clone(), saved.clone()));
        }
        let (_, draft) = draft.get_or_insert_with(|| (name, saved.clone()));
        let changed = *draft != saved;
        (draft, changed)
    }

    /// Keeps the fields in the settings of the project. Those that are as without them are left
    /// out.
    pub(crate) fn save_debugger_page(&mut self, found: &Found) {
        let Some((_, draft)) = self.debugger.pages.draft.take() else {
            return;
        };
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let mut settings = workspace.settings.clone();
        let fields = found.debugger.setup.iter().flat_map(|setup| &setup.fields);
        for field in fields {
            match field.kind {
                FieldKind::Port => {
                    let usual = found.debugger.listens.as_ref().map(|listens| listens.port);
                    let port = draft.port.trim().parse().ok();
                    settings.debug_port = port.filter(|port| Some(*port) != usual);
                }
                FieldKind::Key => {
                    let usual = super::key_of(&super::name(workspace.root()));
                    let key = draft.key.trim();
                    settings.debug_key = (!key.is_empty() && key != usual).then(|| key.to_owned());
                }
                FieldKind::Address => {
                    let address = draft.address.trim();
                    settings.debug_url = (!address.is_empty()).then(|| address.to_owned());
                }
                FieldKind::Adapter => {
                    let command = crate::runs::split_args(&draft.adapter).unwrap_or_default();
                    settings.debug_adapters.remove(&found.debugger.id);
                    if command != settings.debug_adapter {
                        let id = found.debugger.id.clone();
                        settings.debug_adapters.insert(id, command);
                    }
                }
            }
        }
        let file = workspace.root().join(".neruvik/config.json");
        match workspace::write_json(&file, &settings) {
            Ok(()) => {
                workspace.settings = settings;
                self.status = t!("debugger.setup.saved").into_owned();
            }
            Err(error) => {
                // What was typed stays there.
                self.debugger.pages.draft = Some((name_of(found), draft));
                self.status = t!("agent.config_save_failed", error = error).into_owned();
            }
        }
    }

    fn debugger_runner(&self) -> Option<Runner> {
        let workspace = self.workspace.as_ref()?;
        Some(match &self.debugger.pages.target {
            None => Runner::Here(workspace.root().to_path_buf()),
            Some(id) => Runner::Target(Box::new(self.launcher(workspace)), id.clone()),
        })
    }

    /// Looks at the debugger of the open page, unless what is known about it still holds. A run
    /// target is only looked at when the person wants it, as that can start it.
    pub(crate) fn look_at_debugger(&mut self, found: &Found, ctx: &Context) {
        let Some((workspace, runner)) = self.workspace.as_ref().zip(self.debugger_runner()) else {
            return;
        };
        let settings = &workspace.settings;
        let listens = found.debugger.listens.as_ref();
        let pages = &self.debugger.pages;
        if pages.target.is_some() && !pages.asked {
            return;
        }
        let subject = Subject {
            page: name_of(found),
            target: pages.target.clone(),
            port: listens.map(|listens| settings.debug_port.unwrap_or(listens.port)),
            key: listens.map_or_else(String::new, |_| self.debug_key()),
            adapter: settings.adapter_of(&found.debugger.id),
            asked: pages.asked,
            locale: rust_i18n::locale().to_string(),
        };
        let same = |known: Option<&Subject>| known == Some(&subject);
        if same(pages.report.as_ref().map(|(subject, _)| subject))
            || same(pages.work.as_ref().map(|(subject, _)| subject))
        {
            return;
        }
        let target = subject.target.as_ref().and_then(|id| {
            let mut targets = self.run_targets.iter();
            targets.find(|target| target.saved.id == *id)
        });
        let request = SetupRequest {
            debugger: found.debugger.id.clone(),
            root: Some(workspace.root().to_string_lossy().into_owned()),
            os: Some(this_system().0),
            target: target.map(|target| Inside {
                name: target.saved.name.clone(),
                plugin: target.saved.plugin.clone(),
                kind: target.saved.kind.clone(),
                settings: target.settings(),
            }),
            asked: subject.asked,
            port: subject.port,
            key: subject.key.clone(),
            adapter: subject.adapter.clone(),
            results: Vec::new(),
            locale: subject.locale.clone(),
        };
        let (plugins, found) = (self.debugger.known.plugins(), found.clone());
        let work = Work::start(ctx, move |cancel| {
            look(&plugins, &found, request, &runner, cancel)
        });
        self.debugger.pages.work = Some((subject, work));
    }

    /// Writes the file that the person has seen, and has the server read it.
    pub(crate) fn write_debugger_change(&mut self, restart: bool, ctx: &Context) {
        let Some(runner) = self.debugger_runner() else {
            return;
        };
        let Some(asking) = &mut self.debugger.pages.asking else {
            return;
        };
        let Some(write) = asking.change.write.clone() else {
            return;
        };
        // After a failed restart the file is there.
        let written = matches!(asking.problem, Some(Unwritten::Restart(_)));
        let restart = asking.change.restart.clone().filter(|_| restart);
        asking.problem = None;
        asking.writing = Some(Work::start(ctx, move |cancel| {
            if !written || restart.is_none() {
                runner.change(&write, cancel).map_err(Unwritten::Write)?;
            }
            let restart = restart.map_or(Ok(()), |it| runner.change(&it, cancel));
            restart.map_err(Unwritten::Restart)
        }));
    }

    /// Opens the page with the key, once the debugger waits for it.
    pub(crate) fn visit_page(&mut self, ctx: &Context) {
        let key = self.debug_key();
        let waits = self.debugger.session.as_ref().is_some_and(|session| {
            session.listens.is_some()
                && session.key == key
                && session.state == super::State::Running
        });
        if self.debugger.active() && !waits {
            let busy = t!("debugger.setup.page.busy").into_owned();
            self.debugger.pages.visit = Visit::Failed(busy);
            return;
        }
        if !waits {
            self.listen_quietly(ctx);
        }
        self.debugger.pages.visit = Visit::Opening;
    }

    /// The address of the page with the key for Xdebug.
    fn page_to_visit(&self) -> Option<String> {
        let settings = &self.workspace.as_ref()?.settings;
        let mut address = url::Url::parse(settings.debug_url.as_ref()?).ok()?;
        let key = self.debug_key();
        address
            .query_pairs_mut()
            .append_pair("XDEBUG_TRIGGER", &key);
        Some(address.into())
    }

    fn follow_visit(&mut self, ctx: &Context) {
        let visit = self.debugger.pages.visit.clone();
        if !matches!(visit, Visit::Opening | Visit::Waiting { .. }) {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(200));
        if let Some(error) = self.debugger.error.clone() {
            self.debugger.pages.visit = Visit::Failed(error);
            return;
        }
        let Some(session) = &self.debugger.session else {
            if !self.debugger.is_preparing() {
                self.debugger.pages.visit = Visit::Never;
            }
            return;
        };
        if let super::State::Ended(reason) = &session.state {
            self.debugger.pages.visit = Visit::Failed(reason.clone());
            return;
        }
        let next = match visit {
            // Once it names the windows at the port, the port is open.
            Visit::Opening if session.sharing.is_empty() => return,
            Visit::Opening => {
                let met = session.met;
                let Some(address) = self.page_to_visit() else {
                    return;
                };
                ctx.open_url(egui::OpenUrl::new_tab(address));
                let since = Instant::now();
                Visit::Waiting { since, met }
            }
            Visit::Waiting { met, .. } if session.met.0 > met.0 => {
                Visit::Connected(session.program.clone())
            }
            Visit::Waiting { met, .. } if session.met.1 > met.1 => {
                Visit::Stranger(session.stranger.clone().unwrap_or_default())
            }
            Visit::Waiting { since, .. } if since.elapsed() > PATIENCE => Visit::Nobody,
            _ => return,
        };
        self.debugger.pages.visit = next;
    }

    /// Takes what the threads of the pages found.
    pub(super) fn poll_debugger_pages(&mut self, ctx: &Context) {
        self.follow_visit(ctx);
        let pages = &mut self.debugger.pages;
        if let Some((subject, work)) = &pages.work {
            let (report, waits) = work.take();
            if let Some(report) = report {
                pages.report = Some((subject.clone(), report));
            }
            if !waits {
                pages.work = None;
            }
        }
        let Some(asking) = &mut pages.asking else {
            return;
        };
        let Some((done, waits)) = asking.writing.as_ref().map(Work::take) else {
            return;
        };
        if waits {
            return;
        }
        asking.writing = None;
        match done {
            Some(Ok(())) => {
                pages.asking = None;
                pages.check();
            }
            Some(Err(problem)) => {
                let written = matches!(problem, Unwritten::Restart(_));
                asking.problem = Some(problem);
                if written {
                    pages.check();
                }
            }
            None => pages.asking = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_api::debuggers::setup::{Field, Setup};
    use neruvik_plugin_api::debuggers::{Debugger, Listens};

    fn found(kinds: &[FieldKind]) -> Found {
        let fields = kinds.iter().map(|kind| Field {
            kind: *kind,
            hint: String::new(),
            example: String::new(),
        });
        Found {
            plugin: "neruvik.debug-php".into(),
            name: "PHP debugger".into(),
            debugger: Debugger {
                id: "xdebug".into(),
                name: "PHP".into(),
                listens: Some(Listens {
                    port: 9003,
                    ..Listens::default()
                }),
                setup: Some(Setup {
                    name: "Xdebug".into(),
                    fields: fields.collect(),
                    targets: true,
                }),
                ..Debugger::default()
            },
        }
    }

    #[test]
    fn a_field_says_what_is_wrong() {
        let problem = |kind, text: &str| {
            let mut draft = Draft::default();
            *draft.text(kind) = text.into();
            draft.problem(kind).is_some()
        };
        for (kind, right, wrong) in [
            (FieldKind::Port, "9003", "0"),
            (FieldKind::Port, "", "70000"),
            (FieldKind::Key, "neruvik-a.b_c", "a b"),
            (FieldKind::Address, "https://shop.test/a?b=c", "shop.test"),
            (FieldKind::Address, "", "file:///etc"),
            (FieldKind::Adapter, "python -m 'a b'", "python 'a"),
        ] {
            assert!(!problem(kind, right), "{kind:?} {right}");
            assert!(problem(kind, wrong), "{kind:?} {wrong}");
        }
    }

    #[test]
    fn what_is_as_without_it_is_not_saved() {
        let temp = tempfile::tempdir().expect("a directory");
        let root = temp.path().join("shop");
        std::fs::create_dir_all(&root).expect("a directory");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        let workspace = app.workspace.as_mut().expect("a project");
        workspace.settings.debug_adapter = vec!["old".into()];
        let page = found(&[
            FieldKind::Port,
            FieldKind::Key,
            FieldKind::Address,
            FieldKind::Adapter,
        ]);
        let (draft, changed) = app.debugger_draft(&page);
        assert!(!changed);
        assert_eq!((&*draft.port, &*draft.key), ("9003", "neruvik-shop"));
        assert_eq!(draft.adapter, "old", "the one for all languages");
        draft.address = "http://localhost:8080".into();
        draft.adapter = String::new();
        assert!(app.debugger_draft(&page).1);
        app.save_debugger_page(&page);
        assert!(!app.debugger_draft(&page).1);
        let file = root.join(".neruvik/config.json");
        let saved: workspace::Settings = workspace::read_json(&file).expect("the settings");
        assert_eq!((saved.debug_port, &saved.debug_key), (None, &None));
        assert_eq!(saved.debug_url.as_deref(), Some("http://localhost:8080"));
        assert_eq!(saved.adapter_of("xdebug"), [""; 0]);
        assert_eq!(saved.adapter_of("debugpy"), ["old"]);

        let (draft, _) = app.debugger_draft(&page);
        draft.port = "9010".into();
        draft.key = "mine".into();
        app.save_debugger_page(&page);
        let settings = &app.workspace.as_ref().expect("a project").settings;
        assert_eq!(settings.debug_port, Some(9010));
        assert_eq!(app.debug_key(), "mine");
    }
}
