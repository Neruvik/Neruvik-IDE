//! What the editor of run targets asks plugins, away from the thread that draws: the kinds, the
//! settings of a target, its check, and the command of a configuration.
//!
//! Every answer belongs to one question. A new question about the same thing drops the one before,
//! so a late answer never replaces a newer state.

use super::engine::{Cache, Failure, Invocation, StepState};
use super::plugins::Plugins;
use super::{Cancel, Launcher, Target};
use egui::Context;
use neruvik_plugin_api::targets::{Form, Kind};
use std::collections::BTreeMap;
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
        std::thread::spawn(move || {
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
    /// With why the target cannot be used, when the way to it is broken.
    Done(Result<(Form, Option<Failure>), Failure>),
}

/// What is known about one target.
#[derive(Default)]
pub(crate) struct Look {
    pub form: Option<Form>,
    pub problem: Option<Failure>,
    /// The states of the steps, this target first.
    pub steps: Vec<StepState>,
    asked: bool,
    /// Check once the form is there: it is the first one, or an action changed something.
    recheck: bool,
    form_work: Option<Work<FormEvent>>,
    check_work: Option<Work<(usize, StepState)>>,
    cache: Cache,
}

impl Look {
    /// The plugin does not describe the target: only the saved values can be shown.
    pub(crate) fn unknown(&self) -> bool {
        self.form.is_none() && self.problem.is_some()
    }

    /// The choices of the form are still being read.
    pub(crate) fn loading(&self) -> bool {
        self.form_work.is_some()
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

    /// Asks for the form. An earlier question is dropped.
    pub(crate) fn ask(
        &mut self,
        id: &str,
        launcher: Launcher,
        (changed, action): (Option<String>, Option<String>),
        ctx: &Context,
    ) {
        self.recheck |= action.is_some() || !self.asked;
        self.asked = true;
        // The check was about the settings before.
        self.check_work = None;
        self.steps.clear();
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

    /// Checks every step on the way to the target. `again` forgets the results of probes.
    pub(crate) fn check(&mut self, id: &str, launcher: Launcher, again: bool, ctx: &Context) {
        if again {
            self.cache = Cache::default();
            if self.problem.is_some() || self.form.is_none() {
                // The settings did not come either: ask for them, and check after that.
                self.recheck = true;
                self.ask(id, launcher, (None, None), ctx);
                return;
            }
        }
        self.steps.clear();
        let (id, cache) = (id.to_owned(), Cache::clone(&self.cache));
        self.check_work = Some(Work::start(ctx, move |cancel, send| {
            let host = launcher.host(cancel.clone());
            let mut engine = launcher.engine(&host, false);
            engine.cache = cache;
            engine.check(&id, &mut |step, state| send((step, state)));
        }));
    }

    /// Takes the answers that came. True when the target should be checked now: after the first
    /// form, and after an action.
    fn poll(&mut self) -> bool {
        let mut check = false;
        let (form, problem, recheck) = (&mut self.form, &mut self.problem, &mut self.recheck);
        take(&mut self.form_work, |event| match event {
            FormEvent::Shown(shown) => {
                *problem = None;
                *form = Some(shown);
            }
            FormEvent::Done(Ok((done, broken))) => {
                check = std::mem::take(recheck);
                *problem = broken;
                *form = Some(done);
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
        let steps = &mut self.steps;
        take(&mut self.check_work, |(step, state)| {
            if steps.len() <= step {
                steps.resize(step + 1, StepState::Unknown);
            }
            steps[step] = state;
        });
        check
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
    preview: Preview,
    locale: String,
}

/// How long the person has to stop typing before the command is asked for.
const TYPING: f64 = 0.35;

impl Session {
    /// Asks for the kinds of plugins that are new, and takes the answers. Returns the targets to
    /// check now.
    pub(crate) fn poll(&mut self, plugins: &Plugins, ctx: &Context) -> Vec<String> {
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
        take(&mut self.preview.work, |result| {
            self.preview.result = Some(result);
        });
        self.looks
            .iter_mut()
            .filter_map(|(id, look)| look.poll().then(|| id.clone()))
            .collect()
    }

    pub(crate) fn kinds(&self, plugin: &str) -> Option<&Result<Vec<Kind>, String>> {
        self.kinds.get(plugin)
    }

    pub(crate) fn kind(&self, target: &Target) -> Option<&Kind> {
        let kinds = self.kinds.get(&target.saved.plugin)?.as_ref().ok()?;
        kinds.iter().find(|kind| kind.id == target.saved.kind)
    }

    pub(crate) fn look(&self, id: &str) -> Option<&Look> {
        self.looks.get(id)
    }

    pub(crate) fn look_mut(&mut self, id: &str) -> &mut Look {
        self.looks.entry(id.to_owned()).or_default()
    }

    /// Asks for the form of a target the first time it is shown.
    pub(crate) fn open(&mut self, id: &str, launcher: impl FnOnce() -> Launcher, ctx: &Context) {
        let look = self.look_mut(id);
        if !look.asked {
            look.ask(id, launcher(), (None, None), ctx);
        }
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
