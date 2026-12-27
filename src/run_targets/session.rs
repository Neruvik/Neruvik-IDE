//! What the editor of run targets asks plugins, away from the thread that draws: the kinds, the
//! settings of a target, its check, and the command of a configuration.
//!
//! Every answer belongs to one question. A new question about the same thing drops the one before,
//! so a late answer never replaces a newer state.

use super::engine::{Cache, Failure, Invocation, StepState};
use super::plugins::Plugins;
use super::{Cancel, Launcher, Target, depends};
use crate::plugin_ui::fields::Labels;
use crate::workspace;
use egui::Context;
use neruvik_plugin_api::targets::{Form, Kind, Summary};
use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// Work on another thread, given up when it is dropped.
struct Work<T> {
    events: Receiver<T>,
    cancel: Cancel,
}

impl<T> Drop for Work<T> {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

impl<T: Send + 'static> Work<T> {
    fn start(
        ctx: &Context,
        work: impl FnOnce(&Cancel, &mut dyn FnMut(T)) + Send + 'static,
    ) -> Self {
        let (sender, events) = mpsc::channel();
        let cancel = Cancel::default();
        let (ctx, cancelled) = (ctx.clone(), cancel.clone());
        let tools = workspace::tools_dir();
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            work(&cancelled, &mut |event| {
                let _ = sender.send(event);
                ctx.request_repaint();
            });
            drop(sender);
            ctx.request_repaint();
        });
        Self { events, cancel }
    }
}

/// Takes the events that came; true when the work ended.
fn take<T>(work: &mut Option<Work<T>>, mut each: impl FnMut(T)) -> bool {
    let Some(running) = work else {
        return false;
    };
    loop {
        match running.events.try_recv() {
            Ok(event) => each(event),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                *work = None;
                return true;
            }
        }
    }
}

enum FormEvent {
    /// Described, while its choices are still being read.
    Shown(Form),
    /// With why the target cannot be used, or why nothing can be looked at there, when it is
    /// another target on the way that is at fault.
    Done(Result<(Form, Option<Failure>), Failure>),
}

/// Why the settings of a target are asked for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Trigger {
    /// They are shown.
    Shown,
    /// The person changed this field.
    Changed(String),
    /// The person clicked this button.
    Action(String),
}

/// A question that is being answered, with the values that the plugin got.
struct Question {
    trigger: Trigger,
    settings: BTreeMap<String, String>,
}

/// The forms that came for one question.
pub(crate) struct Answer {
    pub trigger: Trigger,
    /// The values that the plugin got, and those that it gave since then.
    pub settings: BTreeMap<String, String>,
    pub forms: Vec<Form>,
    /// The last form is final.
    pub done: bool,
}

/// Who wants a check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Asker {
    /// The editor does it by itself. Then nothing is started, and plugins contact nobody that the
    /// project names.
    #[default]
    Editor,
    Person,
}

/// What came for one target.
#[derive(Default)]
pub(crate) struct News {
    pub answer: Option<Answer>,
    /// The target should be checked now: after the first form, and after an action.
    pub check: Option<Asker>,
}

/// What is known about one target.
#[derive(Default)]
pub(crate) struct Look {
    pub form: Option<Form>,
    pub problem: Option<Failure>,
    /// The labels of options that the plugin gave so far.
    pub labels: Labels,
    /// The states of the steps, this target first.
    pub steps: Vec<StepState>,
    /// What the form was asked about, see [`depends`]: with the target itself, and only what it
    /// runs through.
    pub about: String,
    through: String,
    /// The choices could not be read because something has to be started first.
    unread: bool,
    asked: bool,
    /// Check once the form is there: it is the first one, an action changed something, or the
    /// person asked for a check that needs the form.
    recheck: Option<Asker>,
    /// Who wanted the last check.
    checked: Asker,
    form_work: Option<Work<FormEvent>>,
    question: Option<Question>,
    /// Questions for after the one that is being answered.
    waiting: VecDeque<Trigger>,
    check_work: Option<Work<(usize, StepState)>>,
    cache: Cache,
}

impl Look {
    /// The plugin does not describe the target: only the saved values can be shown.
    pub(crate) fn unknown(&self) -> bool {
        self.form.is_none() && self.problem.is_some()
    }

    /// Nobody could look into the place of the target, so what the form lacks says nothing.
    pub(crate) fn blind(&self) -> bool {
        self.problem.is_some() || self.unread
    }

    /// The choices of the form are still being read.
    pub(crate) fn loading(&self) -> bool {
        self.form_work.is_some() || !self.waiting.is_empty()
    }

    pub(crate) fn checking(&self) -> bool {
        self.check_work.is_some()
    }

    pub(crate) fn failure(&self) -> Option<&Failure> {
        self.problem.as_ref().or_else(|| {
            self.steps.iter().find_map(|state| match state {
                StepState::Failed(failure) => Some(failure),
                _ => None,
            })
        })
    }

    pub(crate) fn step(&self, index: usize) -> StepState {
        self.steps.get(index).cloned().unwrap_or_default()
    }

    /// The settings changed: the check was about those before.
    pub(crate) fn outdate(&mut self) {
        self.check_work = None;
        self.steps.clear();
    }

    /// Asks for the form. A change that is not answered yet is asked again first, with the newer
    /// values, because its answer may set other fields. An action goes on to its end.
    pub(crate) fn ask(&mut self, id: &str, launcher: Launcher, trigger: Trigger, ctx: &Context) {
        if matches!(trigger, Trigger::Action(_)) {
            // The offer of a check belongs to it, so what follows is the same check again.
            self.recheck = Some(self.checked);
        } else if !self.asked {
            self.recheck.get_or_insert_default();
        }
        self.asked = true;
        self.outdate();
        let running = self.question.as_ref().map(|question| &question.trigger);
        let acting = matches!(running, Some(Trigger::Action(_)));
        if let Some(Trigger::Changed(field)) = running
            && trigger != Trigger::Changed(field.clone())
        {
            self.waiting.push_front(Trigger::Changed(field.clone()));
        }
        if !self.waiting.contains(&trigger) {
            self.waiting.push_back(trigger);
        }
        if self.waiting.len() > 1 {
            // Any other answer shows the settings too.
            self.waiting.retain(|trigger| *trigger != Trigger::Shown);
        }
        if !acting {
            self.form_work = None;
            self.question = None;
            self.go_on(id, launcher, ctx);
        }
    }

    /// Whether a question waits and none is being answered.
    pub(crate) fn idles(&self) -> bool {
        self.form_work.is_none() && !self.waiting.is_empty()
    }

    /// Asks the question that waits longest, with the values as they are now.
    pub(crate) fn go_on(&mut self, id: &str, launcher: Launcher, ctx: &Context) {
        let Some(trigger) = self.waiting.pop_front() else {
            return;
        };
        self.about = depends(&launcher.targets, id, true);
        self.through = depends(&launcher.targets, id, false);
        let target = launcher.targets.iter().find(|target| target.saved.id == id);
        self.question = Some(Question {
            trigger: trigger.clone(),
            settings: target.map_or_else(BTreeMap::new, Target::settings),
        });
        let (changed, action) = match trigger {
            Trigger::Shown => (None, None),
            Trigger::Changed(field) => (Some(field), None),
            Trigger::Action(button) => (None, Some(button)),
        };
        let (id, cache) = (id.to_owned(), Cache::clone(&self.cache));
        self.form_work = Some(Work::start(ctx, move |cancel, send| {
            let host = launcher.host(cancel.clone());
            let mut engine = launcher.engine(&host, action.is_some());
            engine.cache = cache;
            let form = engine.form(&id, changed.as_deref(), action.as_deref(), &mut |form| {
                send(FormEvent::Shown(form.clone()));
            });
            send(FormEvent::Done(form));
        }));
    }

    /// The person asks for a check. It forgets what was read before.
    pub(crate) fn check_again(&mut self, id: &str, launcher: Launcher, ctx: &Context) {
        self.cache = Cache::default();
        if self.problem.is_some() || self.form.is_none() {
            // The settings did not come either: ask for them, and check after that.
            self.ask(id, launcher, Trigger::Shown, ctx);
            self.recheck = Some(Asker::Person);
        } else {
            self.check(id, launcher, Asker::Person, ctx);
        }
    }

    /// Checks every step on the way to the target.
    pub(crate) fn check(&mut self, id: &str, launcher: Launcher, asker: Asker, ctx: &Context) {
        self.steps.clear();
        self.checked = asker;
        let asked = asker == Asker::Person;
        let (id, cache) = (id.to_owned(), Cache::clone(&self.cache));
        self.check_work = Some(Work::start(ctx, move |cancel, send| {
            let host = launcher.host(cancel.clone());
            // What the person asked for may start what a run would start, on the whole way.
            let mut engine = launcher.engine(&host, asked);
            engine.cache = cache;
            engine.check(&id, asked, &mut |step, state| send((step, state)));
        }));
    }

    /// Takes the answers that came.
    fn poll(&mut self) -> News {
        let mut forms = Vec::new();
        let mut done = false;
        let (form, problem, unread) = (&mut self.form, &mut self.problem, &mut self.unread);
        let ended = take(&mut self.form_work, |event| match event {
            FormEvent::Shown(shown) => {
                *problem = None;
                forms.push(shown.clone());
                *form = Some(shown);
            }
            FormEvent::Done(Ok((last, broken))) => {
                done = true;
                *unread = matches!(broken, Some(Failure::Waiting(_)));
                *problem = broken.filter(|_| !*unread);
                forms.push(last.clone());
                *form = Some(last);
            }
            FormEvent::Done(Err(failure)) => {
                // Without its plugin a target only has the values that were saved. Settings that
                // the plugin refused can still be repaired in the form before.
                if !matches!(failure, Failure::Failed { refused: true, .. }) {
                    *form = None;
                }
                *problem = Some(failure);
            }
        });
        for view in forms.iter().filter_map(|form| form.view.as_ref()) {
            self.labels.learn(view);
        }
        let last = done || ended;
        let question = if last { self.question.take() } else { None };
        if done {
            // What is left of the work is only its thread.
            self.form_work = None;
        }
        let question = question.as_ref().or(self.question.as_ref());
        let answer = question
            .filter(|_| !forms.is_empty())
            .map(|question| Answer {
                trigger: question.trigger.clone(),
                settings: question.settings.clone(),
                forms,
                done,
            });
        if ended && !done && self.recheck.is_some() {
            // Without settings there was nothing to check. A later form is not what was asked for.
            self.recheck = Some(Asker::Editor);
        }
        let ready = done && self.waiting.is_empty();
        let check = self.recheck.take_if(|_| ready);
        let steps = &mut self.steps;
        let checked = take(&mut self.check_work, |(step, state)| {
            if steps.len() <= step {
                steps.resize(step + 1, StepState::Unknown);
            }
            steps[step] = state;
        });
        let started = !matches!(steps.first(), None | Some(StepState::Skipped));
        if checked && started && std::mem::take(&mut self.unread) {
            // What the choices come from was started for the check.
            self.waiting.push_back(Trigger::Shown);
        }
        News { answer, check }
    }

    /// Notes the values that the plugin gave, so that its next form can change them again.
    pub(crate) fn gave(&mut self, settings: BTreeMap<String, String>) {
        if let Some(question) = &mut self.question {
            question.settings = settings;
        }
    }
}

/// The command that a configuration would run.
#[derive(Default)]
struct Preview {
    key: String,
    /// When the configuration last changed.
    since: f64,
    work: Option<Work<Result<Vec<String>, Failure>>>,
    result: Option<Result<Vec<String>, Failure>>,
}

type KindsWork = Work<Result<Vec<Kind>, String>>;

#[derive(Default)]
pub(crate) struct Session {
    plugins: Plugins,
    kinds: BTreeMap<String, Result<Vec<Kind>, String>>,
    kinds_work: BTreeMap<String, Option<KindsWork>>,
    looks: BTreeMap<String, Look>,
    /// What the plugins say about targets that were not opened yet, by ID.
    summaries: BTreeMap<String, Summary>,
    summaries_work: Option<Work<(String, Summary)>>,
    described: bool,
    preview: Preview,
    locale: String,
}

/// How long the person has to stop typing before the command is asked for.
const TYPING: f64 = 0.35;

impl Session {
    /// Asks for the kinds of plugins that are new, and takes the answers. Returns what came for
    /// each target.
    pub(crate) fn poll(&mut self, plugins: &Plugins, ctx: &Context) -> Vec<(String, News)> {
        let locale = rust_i18n::locale();
        if self.locale != *locale || !self.plugins.same(plugins) {
            // Another set of plugins answers other things.
            *self = Self {
                plugins: plugins.clone(),
                locale: locale.to_string(),
                ..Self::default()
            };
            for plugin in plugins.iter().filter(|plugin| plugin.absence().is_none()) {
                let (plugins, id, name) = (plugins.clone(), plugin.id.clone(), plugin.name.clone());
                let work = Work::start(ctx, move |cancel, send| {
                    let kinds = plugins.kinds(&id, cancel);
                    send(kinds.map_err(|error| error.message(&name)));
                });
                self.kinds_work.insert(plugin.id.clone(), Some(work));
            }
        }
        for (plugin, work) in &mut self.kinds_work {
            take(work, |kinds| {
                self.kinds.insert(plugin.clone(), kinds);
            });
        }
        let summaries = &mut self.summaries;
        take(&mut self.summaries_work, |(id, summary)| {
            summaries.insert(id, summary);
        });
        take(&mut self.preview.work, |result| {
            self.preview.result = Some(result);
        });
        self.looks
            .iter_mut()
            .map(|(id, look)| (id.clone(), look.poll()))
            .collect()
    }

    pub(crate) fn kinds(&self, plugin: &str) -> Option<&Result<Vec<Kind>, String>> {
        self.kinds.get(plugin)
    }

    pub(crate) fn kind(&self, target: &Target) -> Option<&Kind> {
        let kinds = self.kinds.get(&target.saved.plugin)?.as_ref().ok()?;
        kinds.iter().find(|kind| kind.id == target.saved.kind)
    }

    /// Tells the kinds of a plugin that is not there.
    #[cfg(test)]
    pub(crate) fn know(&mut self, plugin: &str, kinds: Vec<Kind>) {
        self.kinds.insert(plugin.into(), Ok(kinds));
    }

    pub(crate) fn look(&self, id: &str) -> Option<&Look> {
        self.looks.get(id)
    }

    pub(crate) fn look_mut(&mut self, id: &str) -> &mut Look {
        self.looks.entry(id.to_owned()).or_default()
    }

    /// Asks for the form of a target the first time it is shown, and again when a target that it
    /// runs through was changed.
    pub(crate) fn open(&mut self, id: &str, launcher: Launcher, ctx: &Context) {
        let look = self.look_mut(id);
        let through = depends(&launcher.targets, id, false);
        if !look.asked || !look.loading() && look.through != through {
            look.recheck.get_or_insert_default();
            look.ask(id, launcher, Trigger::Shown, ctx);
        }
    }

    pub(crate) fn described(&self) -> bool {
        self.described
    }

    /// Asks once what the plugins say about all targets. Nothing is run for it.
    pub(crate) fn describe(&mut self, launcher: Launcher, ctx: &Context) {
        self.described = true;
        self.summaries_work = Some(Work::start(ctx, move |cancel, send| {
            let host = launcher.host(cancel.clone());
            let engine = launcher.engine(&host, false);
            for target in &launcher.targets {
                let id = &target.saved.id;
                if let Some(summary) = engine.summary(id) {
                    send((id.clone(), summary));
                }
            }
        }));
    }

    /// What the plugin says about a target: with its form, or before it was opened.
    pub(crate) fn summary(&self, id: &str) -> Option<&Summary> {
        let form = self.looks.get(id).and_then(|look| look.form.as_ref());
        form.map(|form| &form.summary)
            .or_else(|| self.summaries.get(id))
    }

    /// Why no program can run in a target, as far as it is known.
    pub(crate) fn unusable(&self, target: &Target) -> Option<String> {
        if let Some(kind) = self.kind(target) {
            return kind.unavailable.clone();
        }
        let failed = self.kinds.get(&target.saved.plugin);
        let failed = failed.and_then(|kinds| kinds.as_ref().err());
        failed
            .cloned()
            .or_else(|| self.plugins.problem(&target.saved))
    }

    /// The command of a configuration once it is known. It is asked for when `key` stopped
    /// changing, and never starts anything that a run would.
    pub(crate) fn preview(
        &mut self,
        key: String,
        target: &str,
        invocation: &Invocation,
        launcher: impl FnOnce() -> Launcher,
        ctx: &Context,
    ) -> Option<&Result<Vec<String>, Failure>> {
        let now = ctx.input(|input| input.time);
        if self.preview.key != key {
            let first = self.preview.key.is_empty();
            self.preview = Preview {
                key,
                since: if first { now - TYPING } else { now },
                ..Preview::default()
            };
        }
        if self.preview.result.is_none() && self.preview.work.is_none() {
            let left = self.preview.since + TYPING - now;
            if left > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            } else {
                let cache = Cache::clone(&self.look_mut(target).cache);
                let (launcher, target, invocation) =
                    (launcher(), target.to_owned(), invocation.clone());
                self.preview.work = Some(Work::start(ctx, move |cancel, send| {
                    let host = launcher.host(cancel.clone());
                    let mut engine = launcher.engine(&host, false);
                    engine.cache = cache;
                    let ready = engine.prepare(&target, &invocation);
                    send(ready.map(|ready| ready.display));
                }));
            }
        }
        self.preview.result.as_ref()
    }
}
