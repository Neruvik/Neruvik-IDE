//! What the tab with run configurations and run targets edits, and how it is saved.

use super::{Chosen, TEMPLATES, compose, make_targets, template_name, unique_name, validate};
use crate::preferences::Page as Preferences;
use crate::run_targets::paths::same_directory;
use crate::run_targets::session::{Answer, Look, Session, Trigger};
use crate::run_targets::{Launcher, Proposed, Saved, Secret, Secrets, Target, Typed};
use crate::workspace::{self, RunConfig};
use crate::{App, Context, RunTarget, Workspace, tools};
use egui::Ui;
use neruvik_plugin_api::targets::{Form, Kind, PathPair, Store};
use neruvik_plugin_api::ui::View;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// What the right side of the tab shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Page {
    /// A configuration, by its place in the list.
    Config(usize),
    /// This computer.
    Local,
    /// A target, by its ID.
    Target(String),
    /// The kinds of targets to add.
    New,
}

/// A pair of paths being typed.
pub(super) struct PathDraft {
    /// The pair that it replaces. A place in the list would not do: the plugin can find other
    /// pairs meanwhile, which moves the others.
    pub old: Option<PathPair>,
    pub project: String,
    pub target: String,
    /// Why it was not taken.
    pub refused: Option<String>,
}

/// The pairs of paths that a plugin found for a target.
struct Found {
    /// The settings that they were found for.
    about: String,
    /// None while nobody could look.
    paths: Option<Vec<PathPair>>,
    /// The settings changed since then, so the next ones are taken.
    due: bool,
}

/// Which configuration a page shows, so that it stays shown after the list changed.
enum Shown {
    Own(usize),
    Detected(String),
}

pub(crate) struct Editor {
    /// The configurations of the person, then the detected ones.
    pub drafts: Vec<RunConfig>,
    /// How many of them are the person's.
    own: usize,
    /// The person's configurations as the project's file has them.
    pub saved: Vec<RunConfig>,
    /// The detected drafts as they were detected: one that differs was changed, and saving
    /// makes it the person's.
    pristine: Vec<RunConfig>,
    /// All that the project has to run, also the hidden ones.
    detected: Vec<RunConfig>,
    hidden: Vec<String>,
    saved_hidden: Vec<String>,
    pub targets: Vec<Target>,
    pub saved_targets: Vec<Target>,
    pub page: Page,
    pub error: Option<String>,
    /// The targets of the project's Makefile.
    pub(super) make: Vec<String>,
    /// Secrets typed or removed and not saved yet.
    pub(super) typed: Typed,
    /// Pairs of paths that the plugins found last, by target.
    found: BTreeMap<String, Found>,
    pub(super) path: Option<PathDraft>,
    /// A field was typed in at this time, and the plugin has not heard of it.
    pub(super) typing: Option<(String, String, f64)>,
    pub session: Session,
    /// The tab is being closed with unsaved changes.
    pub closing: bool,
    /// The target to delete once the person knows what uses it.
    pub(super) removing: Option<String>,
    /// The drafts are being saved: their secrets are on the way to the credential store.
    pub(super) saving: Option<Saving>,
}

/// What is being saved. The person can go on editing meanwhile.
pub(super) struct Saving {
    /// The configurations that become the person's: theirs, then the detected ones they changed.
    configs: Vec<RunConfig>,
    /// How many of them were theirs.
    own: usize,
    hidden: Vec<String>,
    /// The targets as they were typed.
    typed_targets: Vec<Target>,
    /// The same with each value where it is kept.
    targets: Vec<Target>,
    typed: Typed,
    then: Then,
    result: Receiver<Result<(), String>>,
}

/// What happens once the drafts are saved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Then {
    Stay,
    /// Run this configuration.
    Run(Chosen),
    /// Close the tab.
    Close,
}

/// What the person did in the tab.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    Open(Page),
    Template(usize),
    Duplicate(usize),
    DeleteConfig(usize),
    /// Stops showing a detected configuration.
    Hide(usize),
    /// Shows a hidden one again, by what it was detected from.
    Restore(String),
    Discard,
    Save,
    /// Saves and runs the configuration.
    Run(usize),
    /// A new target of this plugin and kind.
    Add(String, Box<Kind>),
    /// Deletes a target, or asks first when something uses it.
    DeleteTarget(String),
    /// The answer to that question.
    Remove(bool),
    Check(String),
    /// Fields of the target's form changed, or a button of it or the offer of a failed check was
    /// clicked. The plugin describes the form again after each one.
    Ask(String, Vec<Trigger>),
    EnablePlugin(String),
    /// Allows an installed Marketplace plugin to run.
    AllowPlugin(String),
    InstallPlugin(String),
    Plugins,
    /// The answer to the question about unsaved changes.
    Close {
        save: bool,
    },
    KeepOpen,
}

fn validate_targets(targets: &[Target]) -> Result<(), (String, String)> {
    let mut names = BTreeSet::new();
    for target in targets {
        let name = target.saved.name.trim();
        let message = if name.is_empty() {
            t!("targets.error.name_required")
        } else if names.insert(name) {
            continue;
        } else {
            t!("targets.error.name_duplicate", name = name)
        };
        return Err((target.saved.id.clone(), message.into_owned()));
    }
    Ok(())
}

/// Puts a value where its field is kept, and nowhere else.
fn put(target: &mut Target, field: &str, value: String, store: Store) {
    let (settings, values) = (&mut target.saved.settings, &mut target.local.values);
    match store {
        Store::Project => {
            values.remove(field);
            settings.insert(field.into(), value);
        }
        Store::Computer => {
            settings.remove(field);
            values.insert(field.into(), value);
        }
        Store::Secret => {
            settings.remove(field);
            values.remove(field);
        }
    }
}

/// Takes values out of the project's file that it should not have, when this computer has its own.
/// What the plugin does not know stays as it is, and so do values that the person has not accepted:
/// saving something else is no answer to them.
fn settle(target: &mut Target, form: &Form) {
    let values = target.saved.settings.iter();
    let values: Vec<_> = values
        .map(|(field, value)| (field.clone(), value.clone()))
        .collect();
    for (field, value) in values {
        let known = target.local.values.get(&field).cloned();
        match (form.store(&field), known) {
            (Store::Project, _) => {}
            (Store::Computer, None) if !value.is_empty() => {}
            (store, known) => put(target, &field, known.unwrap_or(value), store),
        }
    }
}

/// A field of a target with the secret to keep. Without a value the one that is kept is removed.
struct SecretChange {
    target: Saved,
    field: String,
    value: Option<Secret>,
}

/// Writes secrets to the credential store on another thread.
fn write_secrets(
    secrets: Secrets,
    root: &Path,
    changes: Vec<SecretChange>,
    ctx: &Context,
) -> Receiver<Result<(), String>> {
    let (sender, result) = mpsc::channel();
    if changes.is_empty() {
        let _ = sender.send(Ok(()));
        return result;
    }
    let (root, ctx) = (root.to_path_buf(), ctx.clone());
    std::thread::spawn(move || {
        let written = changes.iter().try_for_each(|change| {
            let value = change.value.as_ref().map(Secret::expose);
            secrets.write(&root, &change.target, &change.field, value)
        });
        let _ = sender.send(written);
        ctx.request_repaint();
    });
    result
}

impl Editor {
    fn new(workspace: &Workspace, targets: &[Target], selected: usize) -> Self {
        let page = if workspace.runs.is_empty() {
            Page::Local
        } else {
            Page::Config(selected.min(workspace.runs.len() - 1))
        };
        let own = workspace.settings.run_configurations.len();
        let own = own.min(workspace.runs.len());
        Self {
            drafts: workspace.runs.clone(),
            own,
            saved: workspace.runs[..own].to_vec(),
            pristine: workspace.runs[own..].to_vec(),
            detected: workspace.detected.clone(),
            hidden: workspace.settings.hidden_runs.clone(),
            saved_hidden: workspace.settings.hidden_runs.clone(),
            targets: targets.to_vec(),
            saved_targets: targets.to_vec(),
            page,
            error: None,
            make: make_targets(workspace.root()),
            typed: Typed::new(),
            found: BTreeMap::new(),
            path: None,
            typing: None,
            session: Session::default(),
            closing: false,
            removing: None,
            saving: None,
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.drafts[..self.own] != self.saved
            || self.hidden != self.saved_hidden
            || self.changed().next().is_some()
            || self.targets != self.saved_targets
            || !self.typed.is_empty()
            || self.saving.is_some()
    }

    /// How many of the drafts are the person's.
    pub(super) fn own(&self) -> usize {
        self.own
    }

    /// The hidden configurations that the project still has, to bring back.
    pub(super) fn hidden(&self) -> impl Iterator<Item = &RunConfig> {
        self.detected.iter().filter(|config| {
            let id = config.detected.as_ref();
            id.is_some_and(|id| self.hidden.contains(id))
        })
    }

    /// The detected drafts that the person changed.
    fn changed(&self) -> impl Iterator<Item = &RunConfig> {
        let detected = self.drafts[self.own..].iter();
        detected.filter(|config| !self.pristine.contains(config))
    }

    /// What saving makes the person's configurations.
    fn kept(&self) -> Vec<RunConfig> {
        let own = self.drafts[..self.own].iter();
        own.chain(self.changed()).cloned().collect()
    }

    /// Takes what the project has to run now.
    pub(super) fn follow(&mut self, detected: &[RunConfig], make: Vec<String>) {
        self.make = make;
        self.detected = detected.to_vec();
        // While saving, the drafts follow once the files are written.
        if self.saving.is_none() {
            let shown = self.shown();
            self.rebuild(shown);
        }
    }

    fn shown(&self) -> Option<Shown> {
        let Page::Config(index) = self.page else {
            return None;
        };
        let detected = self.drafts.get(index)?.detected.clone();
        match detected {
            Some(id) if index >= self.own => Some(Shown::Detected(id)),
            _ => Some(Shown::Own(index)),
        }
    }

    /// Makes the detected drafts again. Those that the person changed stay as they are, also
    /// when what they were detected from is gone.
    fn rebuild(&mut self, shown: Option<Shown>) {
        let changed: Vec<_> = self.changed().cloned().collect();
        let mut drafts = compose(&self.drafts[..self.own], &self.detected, &self.hidden);
        self.pristine = drafts[self.own..].to_vec();
        for config in changed {
            let mut listed = drafts[self.own..].iter_mut();
            match listed.find(|other| other.detected == config.detected) {
                Some(slot) => *slot = config,
                None => drafts.push(config),
            }
        }
        self.drafts = drafts;
        match shown {
            Some(Shown::Own(index)) => self.show_config(index),
            Some(Shown::Detected(id)) => {
                let at = self.drafts.iter();
                let at = at
                    .map(|config| config.detected.as_ref())
                    .position(|other| other == Some(&id));
                let Page::Config(before) = self.page else {
                    return;
                };
                self.show_config(at.unwrap_or(before));
            }
            None => {}
        }
    }

    /// Shows the configuration at `index`, or the one nearest to it.
    fn show_config(&mut self, index: usize) {
        self.page = match self.drafts.len() {
            0 => Page::Local,
            left => Page::Config(index.min(left - 1)),
        };
    }

    /// What was written is saved now. Changed detected ones are the person's from here on;
    /// what was typed since stays in the drafts.
    fn take_over(&mut self, configs: Vec<RunConfig>, own: usize, hidden: Vec<String>) {
        let shown = self.shown();
        for config in &configs[own..] {
            let mut listed = self.drafts[self.own..].iter();
            if let Some(at) = listed.position(|other| other.detected == config.detected) {
                let draft = self.drafts.remove(self.own + at);
                self.drafts.insert(self.own, draft);
                self.own += 1;
                self.pristine
                    .retain(|other| other.detected != config.detected);
            }
        }
        self.saved = configs;
        self.saved_hidden = hidden;
        self.rebuild(shown);
    }

    pub(super) fn target(&self, id: &str) -> Option<&Target> {
        self.targets.iter().find(|target| target.saved.id == id)
    }

    pub(super) fn target_mut(&mut self, id: &str) -> Option<&mut Target> {
        self.targets.iter_mut().find(|target| target.saved.id == id)
    }

    /// The launcher for the targets as they are typed.
    pub(super) fn launcher(&self, base: &Launcher) -> Launcher {
        let mut targets = self.targets.clone();
        for ((id, field), value) in &self.typed {
            let target = targets.iter_mut().find(|target| target.saved.id == *id);
            if let Some(target) = target {
                if value.is_none() {
                    target.local.secrets.remove(field);
                } else {
                    target.local.secrets.insert(field.clone());
                }
            }
        }
        Launcher {
            targets,
            typed: self.typed.clone(),
            ..base.clone()
        }
    }

    /// The target that one runs through. Only its plugin knows which setting that is: while it does
    /// not say, none is known, because any other value can be the same as the ID of a target.
    pub(super) fn through(&self, target: &Target) -> Option<&Target> {
        let field = self.session.kind(target)?.through_field.as_ref()?;
        self.target(&target.settings().remove(field)?)
    }

    /// The names of the targets that run through one, and of the configurations that run in it.
    pub(super) fn users(&self, id: &str) -> (Vec<&str>, Vec<&str>) {
        let through = |target: &&Target| {
            let through = self.through(target);
            target.saved.id != id && through.is_some_and(|other| other.saved.id == id)
        };
        let targets = self.targets.iter().filter(through);
        let inside = |config: &&RunConfig| config.target.as_deref() == Some(id);
        let configs = self.drafts.iter().filter(inside);
        (
            targets.map(|target| target.saved.name.as_str()).collect(),
            configs.map(|config| config.name.as_str()).collect(),
        )
    }

    /// The targets that a program of this one goes through: this one first.
    pub(super) fn way(&self, id: &str) -> Vec<&Target> {
        let mut way: Vec<&Target> = Vec::new();
        let mut next = self.target(id);
        while let Some(target) = next.filter(|target| !way.contains(target)) {
            way.push(target);
            next = self.through(target);
        }
        way
    }

    /// The values of a target that its form shows, and those that wait for the person.
    pub(super) fn values(&self, id: &str) -> (BTreeMap<String, String>, Vec<Proposed>) {
        let Some(target) = self.target(id) else {
            return (BTreeMap::new(), Vec::new());
        };
        let form = self.session.look(id).and_then(|look| look.form.as_ref());
        let proposed = form.map_or_default(|form| target.proposed(form));
        let mut values = target.settings();
        values.retain(|field, _| !proposed.iter().any(|it| it.field == *field));
        (values, proposed)
    }

    /// Takes over the values that wait, or leaves their fields empty.
    pub(super) fn answer_proposed(&mut self, id: &str, accepted: bool) -> Vec<Trigger> {
        let (_, proposed) = self.values(id);
        let answer = |proposed: Proposed| {
            let value = if accepted {
                proposed.value
            } else {
                String::new()
            };
            self.set(id, &proposed.field, value);
            Trigger::Changed(proposed.field)
        };
        proposed.into_iter().map(answer).collect()
    }

    /// Sets the value of a field of a target's form.
    pub(super) fn set(&mut self, id: &str, field: &str, value: String) {
        let form = self.session.look(id).and_then(|look| look.form.as_ref());
        let store = form.map_or(Store::Project, |form| form.store(field));
        if store == Store::Secret {
            let secret = Secret::new(value.clone());
            self.typed.insert((id.into(), field.into()), Some(secret));
        }
        if let Some(target) = self.target_mut(id) {
            put(target, field, value, store);
        }
    }

    /// Takes the answers of plugins into the drafts.
    fn poll(&mut self, base: &Launcher, ctx: &Context) {
        for (id, news) in self.session.poll(&base.plugins, ctx) {
            if let Some(answer) = news.answer {
                self.take_answer(&id, answer);
            }
            if self.session.look(&id).is_some_and(Look::idles) {
                let launcher = self.launcher(base);
                self.session.look_mut(&id).go_on(&id, launcher, ctx);
            }
            if let Some(asker) = news.check {
                let launcher = self.launcher(base);
                self.session.look_mut(&id).check(&id, launcher, asker, ctx);
            }
        }
        if !self.session.described() {
            let launcher = self.launcher(base);
            self.session.describe(launcher, ctx);
        }
        self.note_first_settings();
        // Pairs of paths can change with any answer, not only with those that lead to a check.
        let forms: Vec<_> = self
            .targets
            .iter()
            .filter_map(|target| {
                let look = self.session.look(&target.saved.id)?;
                (!look.loading()).then_some(())?;
                let form = look.form.as_ref()?;
                let paths = (!look.blind()).then(|| form.paths.clone());
                Some((target.saved.id.clone(), look.about.clone(), paths))
            })
            .collect();
        for (id, about, paths) in forms {
            self.adopt_paths(&id, about, paths);
        }
    }

    /// Remembers what each target was first asked about. Its settings can change before the first
    /// answer is complete, and then the pairs that come are those of other settings.
    fn note_first_settings(&mut self) {
        for target in &self.targets {
            let id = &target.saved.id;
            let look = self.session.look(id);
            let Some(look) = look.filter(|look| !look.about.is_empty()) else {
                continue;
            };
            if !self.found.contains_key(id) {
                let found = Found {
                    about: look.about.clone(),
                    paths: None,
                    due: !self.saved_targets.iter().any(|saved| saved.saved.id == *id),
                };
                self.found.insert(id.clone(), found);
            }
        }
    }

    /// Takes the values that an answer has for the fields: those that the plugin sets, and the
    /// first ones of fields that are new.
    fn take_answer(&mut self, id: &str, mut answer: Answer) {
        let saved = |target: &Target| target.saved.id == id;
        let new = !self.saved_targets.iter().any(saved);
        let changed = answer.trigger != Trigger::Shown;
        for form in &answer.forms {
            if changed {
                self.obey(id, form, &answer.trigger, &mut answer.settings);
            }
        }
        if let Some(form) = answer.forms.last().filter(|_| answer.done)
            && (new || changed)
        {
            self.adopt(id, form);
        }
        self.session.look_mut(id).gave(answer.settings);
    }

    /// Gives fields the values that the plugin sets in its answer. `asked` has the values that
    /// it knew: what the person entered since then stays.
    fn obey(
        &mut self,
        id: &str,
        form: &Form,
        trigger: &Trigger,
        asked: &mut BTreeMap<String, String>,
    ) {
        let Some(now) = self.target(id).map(Target::settings) else {
            return;
        };
        if let Trigger::Changed(field) = trigger
            && now.get(field) != asked.get(field)
        {
            // It depends on a value that is gone. The plugin hears of the new one next.
            return;
        }
        for (field, value) in form.view.iter().flat_map(|view| &view.set) {
            let free = now.get(field) == asked.get(field);
            if free && let Some(target) = self.target_mut(id) {
                put(target, field, value.clone(), form.store(field));
                asked.insert(field.clone(), value.clone());
            }
        }
    }

    /// Gives fields without a value the one that the plugin starts with.
    fn adopt(&mut self, id: &str, form: &Form) {
        let Some(target) = self.target_mut(id) else {
            return;
        };
        let known = target.settings();
        for control in form.view.iter().flat_map(View::controls) {
            let store = form.store(&control.id);
            let initial = control.initial().filter(|initial| !initial.is_empty());
            if let Some(initial) = initial
                && !known.contains_key(&control.id)
                && store != Store::Secret
            {
                put(target, &control.id, initial, store);
            }
        }
    }

    /// Takes the pairs of paths that a plugin found when they are new: those of a target that was
    /// just added, or after its settings changed. What the person wrote stays. `about` is what
    /// they were found for: other pairs are those of another place. Without `paths` nobody could
    /// look, which says nothing about the pairs that are there.
    fn adopt_paths(&mut self, id: &str, about: String, paths: Option<Vec<PathPair>>) {
        let new = !self
            .saved_targets
            .iter()
            .any(|target| target.saved.id == id);
        let before = self.found.remove(id);
        let moved = before.as_ref().is_some_and(|before| before.about != about);
        let due = before.as_ref().map_or(new, |before| before.due) || moved;
        let known = before.and_then(|before| before.paths);
        let Some(paths) = paths else {
            if moved {
                self.replace_paths(id, Vec::new());
            }
            let found = Found {
                about,
                paths: known.filter(|_| !moved),
                due,
            };
            self.found.insert(id.to_owned(), found);
            return;
        };
        let changed = match &known {
            // The same pairs for other settings: one that the person removed stays away.
            Some(before) if *before == paths => moved && paths.is_empty(),
            Some(_) => due || !paths.is_empty(),
            None => due,
        };
        if changed {
            self.replace_paths(id, paths.clone());
        }
        let lost = paths.is_empty() && !changed;
        let found = Found {
            about,
            paths: known.filter(|_| lost).or(Some(paths)),
            due: false,
        };
        self.found.insert(id.to_owned(), found);
    }

    /// Puts pairs that a plugin found in the place of those that it found before.
    fn replace_paths(&mut self, id: &str, paths: Vec<PathPair>) {
        if let Some(target) = self.target_mut(id) {
            let own = &mut target.saved.paths;
            own.retain(|pair| pair.origin.is_empty());
            for pair in paths {
                if !own
                    .iter()
                    .any(|own| own.origin.is_empty() && same_directory(own, &pair))
                {
                    own.push(pair);
                }
            }
        }
    }

    /// Puts a pair that the person wrote in the place of the one that was opened, wherever that is
    /// now, or adds it.
    pub(super) fn write_pair(&mut self, id: &str, old: Option<&PathPair>, pair: PathPair) {
        let Some(target) = self.target_mut(id) else {
            return;
        };
        let pairs = &mut target.saved.paths;
        // What a plugin found for the same directory does not count any more.
        pairs.retain(|other| {
            other.origin.is_empty() || Some(other) == old || !same_directory(&pair, other)
        });
        match pairs.iter_mut().find(|known| Some(&**known) == old) {
            Some(known) => *known = pair,
            None => pairs.push(pair),
        }
    }

    /// Adds this one, under a name that no other has.
    pub(crate) fn take(&mut self, mut config: RunConfig) {
        let names = self.drafts.iter().map(|config| config.name.as_str());
        config.name = unique_name(&names, &config.name);
        self.add_config(config, self.own);
    }

    /// Shows one of the configurations of the project, by its place among them.
    pub(crate) fn choose(&mut self, index: usize) {
        self.show_config(index);
    }

    /// Adds a configuration of the person, which all come before the detected ones.
    fn add_config(&mut self, config: RunConfig, at: usize) {
        self.own += 1;
        self.drafts.insert(at, config);
        self.page = Page::Config(at);
    }

    fn add_target(&mut self, plugin: String, kind: &Kind) -> Result<(), String> {
        let mut bytes = [0; 6];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        // Never the ID of a target that was deleted, which a configuration may still name.
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let names = self.targets.iter().map(|target| target.saved.name.as_str());
        let name = unique_name(&names, &kind.name);
        self.targets.push(Target {
            saved: Saved {
                id: id.clone(),
                name,
                plugin,
                kind: kind.id.clone(),
                kind_name: kind.name.clone(),
                ..Saved::default()
            },
            ..Target::default()
        });
        self.page = Page::Target(id);
        Ok(())
    }

    fn delete_target(&mut self, id: &str) {
        let Some(at) = self.targets.iter().position(|target| target.saved.id == id) else {
            return;
        };
        self.targets.remove(at);
        self.typed.retain(|(target, _), _| target != id);
        let next = self.targets.get(at).or_else(|| self.targets.last());
        self.page = next.map_or(Page::Local, |target| Page::Target(target.saved.id.clone()));
    }

    /// What only changes the drafts. Returns the actions that need the app.
    pub(super) fn act(&mut self, action: Action) -> Option<Action> {
        match action {
            Action::Open(page) => {
                self.page = page;
                self.path = None;
            }
            Action::Template(index) => {
                let (name, program, args, directory) = TEMPLATES.get(index)?;
                let names = self.drafts.iter().map(|config| config.name.as_str());
                let config = RunConfig {
                    name: unique_name(&names, &template_name(name)),
                    program: (*program).into(),
                    args: (*args).into(),
                    directory: (*directory).into(),
                    ..RunConfig::default()
                };
                self.add_config(config, self.own);
            }
            Action::Duplicate(index) => {
                let mut copy = self.drafts.get(index)?.clone();
                copy.detected = None;
                let names = self.drafts.iter().map(|config| config.name.as_str());
                copy.name = unique_name(&names, &copy.name);
                self.add_config(copy, (index + 1).min(self.own));
            }
            Action::DeleteConfig(index) => {
                if index < self.own {
                    self.drafts.remove(index);
                    self.own -= 1;
                    // What it was detected from is offered again.
                    self.rebuild(None);
                    self.show_config(index);
                }
            }
            Action::Hide(index) => {
                let id = self.drafts.get(index).filter(|_| index >= self.own)?;
                let id = id.detected.clone()?;
                self.drafts.remove(index);
                self.pristine
                    .retain(|config| config.detected.as_ref() != Some(&id));
                self.hidden.push(id);
                self.show_config(index);
            }
            Action::Restore(id) => {
                self.hidden.retain(|hidden| *hidden != id);
                self.rebuild(None);
                let mut list = self.drafts.iter();
                if let Some(at) = list.position(|config| config.detected.as_ref() == Some(&id)) {
                    self.page = Page::Config(at);
                }
            }
            Action::Discard if self.saving.is_some() => {}
            Action::Discard => {
                self.hidden.clone_from(&self.saved_hidden);
                self.drafts = compose(&self.saved, &self.detected, &self.hidden);
                self.own = self.saved.len();
                self.pristine = self.drafts[self.own..].to_vec();
                self.targets.clone_from(&self.saved_targets);
                self.typed.clear();
                self.found.clear();
                self.session = Session::default();
                self.error = None;
                self.page = match &self.page {
                    Page::Config(index) if *index >= self.drafts.len() => Page::Local,
                    Page::Target(id) if self.target(id).is_none() => Page::Local,
                    page => page.clone(),
                };
            }
            Action::Add(plugin, kind) => {
                if let Err(error) = self.add_target(plugin, &kind) {
                    self.error = Some(error);
                }
            }
            Action::DeleteTarget(id) => {
                let (targets, configs) = self.users(&id);
                if targets.is_empty() && configs.is_empty() {
                    self.delete_target(&id);
                } else {
                    self.removing = Some(id);
                }
            }
            Action::Remove(sure) => {
                if let Some(id) = self.removing.take().filter(|_| sure) {
                    self.delete_target(&id);
                }
            }
            Action::KeepOpen => self.closing = false,
            other => return Some(other),
        }
        None
    }
}

impl App {
    pub(crate) fn open_run_editor(&mut self) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        // What was typed in an open tab stays there.
        if self.run_editor.is_none() {
            self.run_editor = Some(Editor::new(workspace, &self.run_targets, self.task));
        }
        self.show_tool(tools::Tool::Runs);
        self.detect_soon();
    }

    /// Whether the tab has changes that are not saved.
    pub(crate) fn runs_dirty(&self) -> bool {
        self.run_editor.as_ref().is_some_and(Editor::dirty)
    }

    /// Closes the tab, or asks first when it has unsaved changes.
    pub(crate) fn close_run_editor(&mut self) {
        match &mut self.run_editor {
            Some(Editor {
                saving: Some(saving),
                ..
            }) => saving.then = Then::Close,
            Some(editor) if editor.dirty() => editor.closing = true,
            _ => self.run_editor = None,
        }
    }

    /// Saves the drafts, and then does what is asked. The credential store can take long or ask
    /// the person, so secrets are written on another thread, and the files once they are kept.
    /// Without secrets the files are written at once.
    ///
    /// # Errors
    /// Fails when a draft is not valid or a file cannot be written.
    pub(crate) fn save_run_configurations(
        &mut self,
        then: Then,
        ctx: &Context,
    ) -> Result<(), String> {
        let (Some(workspace), Some(editor)) = (&self.workspace, &mut self.run_editor) else {
            return Ok(());
        };
        if let Some(saving) = &mut editor.saving {
            // A configuration to run would be one of the drafts, not of what is being saved.
            if !matches!(then, Then::Run(_)) {
                saving.then = then;
            }
            return Ok(());
        }
        let kept = editor.kept();
        if let Err((index, message)) = validate(&kept) {
            // The person's own come first, in the drafts too.
            let at = (index >= editor.own).then(|| {
                let mut drafts = editor.drafts.iter();
                drafts.position(|draft| *draft == kept[index])
            });
            editor.page = Page::Config(at.flatten().unwrap_or(index));
            return Err(message);
        }
        if let Err((id, message)) = validate_targets(&editor.targets) {
            editor.page = Page::Target(id);
            return Err(message);
        }
        let mut targets = editor.targets.clone();
        for target in &mut targets {
            let id = &target.saved.id;
            for ((_, field), value) in editor.typed.iter().filter(|((typed, _), _)| typed == id) {
                if value.is_some() {
                    target.local.secrets.insert(field.clone());
                } else {
                    target.local.secrets.remove(field);
                }
            }
            let look = editor.session.look(id);
            if let Some(form) = look.and_then(|look| look.form.as_ref()) {
                settle(target, form);
            }
        }
        let change = |((id, field), value): (&(String, String), &Option<Secret>)| {
            let target = editor.target(id)?;
            Some(SecretChange {
                target: target.saved.clone(),
                field: field.clone(),
                value: value.clone(),
            })
        };
        let changes: Vec<_> = editor.typed.iter().filter_map(change).collect();
        let done = changes.is_empty();
        let secrets = self.target_storage.secrets.clone();
        let result = write_secrets(secrets, workspace.root(), changes, ctx);
        editor.saving = Some(Saving {
            configs: kept,
            own: editor.own,
            hidden: editor.hidden.clone(),
            typed_targets: editor.targets.clone(),
            targets,
            typed: editor.typed.clone(),
            then,
            result,
        });
        if done {
            return self.finish_saving(ctx);
        }
        Ok(())
    }

    /// Goes on with saving once the credential store answered.
    fn finish_saving(&mut self, ctx: &Context) -> Result<(), String> {
        let Some(editor) = &mut self.run_editor else {
            return Ok(());
        };
        let Some(saving) = &editor.saving else {
            return Ok(());
        };
        let result = match saving.result.try_recv() {
            Err(TryRecvError::Empty) => return Ok(()),
            Err(TryRecvError::Disconnected) => Err(t!("targets.error.store_lost").into_owned()),
            Ok(result) => result,
        };
        let Some(saving) = editor.saving.take() else {
            return Ok(());
        };
        result?;
        let then = saving.then.clone();
        self.write_drafts(saving, ctx)?;
        match then {
            Then::Stay => {}
            Then::Run(chosen) => self.run_chosen(&chosen, ctx),
            // What was typed meanwhile is not lost.
            Then::Close => self.close_run_editor(),
        }
        Ok(())
    }

    /// Writes the files of what is saved, and takes it over. Later edits stay in the drafts.
    fn write_drafts(&mut self, saving: Saving, ctx: &Context) -> Result<(), String> {
        let (Some(workspace), Some(editor)) = (&mut self.workspace, &mut self.run_editor) else {
            return Ok(());
        };
        let Saving {
            configs,
            own,
            hidden,
            typed_targets,
            targets,
            typed,
            ..
        } = saving;
        let root = workspace.root().to_path_buf();
        self.target_storage
            .save(&root, &editor.saved_targets, &targets)?;
        let mut settings = workspace.settings.clone();
        // Saving a target alone does not touch what is said about configurations.
        if configs != editor.saved || hidden != editor.saved_hidden {
            settings.run_configurations.clone_from(&configs);
            settings.hidden_runs.clone_from(&hidden);
        }
        settings.run_targets = targets.iter().map(|target| target.saved.clone()).collect();
        workspace::write_json(&root.join(".neruvik/config.json"), &settings)
            .map_err(|error| error.to_string())?;
        let old = std::mem::replace(&mut workspace.settings, settings);
        let old = old.run_configurations;
        editor.take_over(configs, own, hidden);
        for target in &mut editor.targets {
            let find = |other: &&Target| other.saved.id == target.saved.id;
            if let Some(saved) = targets.iter().find(find) {
                if typed_targets.iter().find(find) == Some(target) {
                    target.clone_from(saved);
                } else {
                    target.local.secrets.clone_from(&saved.local.secrets);
                }
            }
        }
        editor
            .typed
            .retain(|key, value| typed.get(key) != Some(value));
        let before = std::mem::replace(&mut editor.saved_targets, targets.clone());
        // Nothing uses the secrets of targets that are gone from the files now.
        let gone = before
            .iter()
            .filter(|old| !targets.iter().any(|kept| kept.saved.id == old.saved.id));
        let gone: Vec<_> = gone
            .flat_map(|old| old.local.secrets.iter().map(|field| (&old.saved, field)))
            .map(|(target, field)| SecretChange {
                target: target.clone(),
                field: field.clone(),
                value: None,
            })
            .collect();
        if !gone.is_empty() {
            let secrets = self.target_storage.secrets.clone();
            self.old_secrets
                .push(write_secrets(secrets, &root, gone, ctx));
        }
        self.run_targets = targets;
        let new = &workspace.settings.run_configurations;
        self.execution.runs.follow(&old, new);
        if let Some(fix) = &mut self.fix {
            fix.key.follow(&old, new);
        }
        let selected = match editor.page {
            Page::Config(index) => index,
            _ => self.task,
        };
        let waiting = self.wanted_run.is_some();
        self.recompose_runs();
        // A configuration that was renamed is not found by its name.
        if !waiting && self.wanted_run.take().is_some() {
            let last = self.workspace.as_ref().map_or(0, |w| w.runs.len());
            self.task = selected.min(last.saturating_sub(1));
        }
        self.persist_session();
        self.status = t!("runs.status.saved").into_owned();
        Ok(())
    }

    /// Saves the drafts. The tab shows why it did not work.
    fn save_runs(&mut self, then: Then, ctx: &Context) {
        let result = self.save_run_configurations(then, ctx);
        self.show_saved(result);
    }

    /// Takes the answer of the credential store, also while the tab is not shown.
    pub(crate) fn poll_run_editor(&mut self, ctx: &Context) {
        self.old_secrets.retain(|work| match work.try_recv() {
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) | Ok(Ok(())) => false,
            Ok(Err(error)) => {
                self.status = error;
                false
            }
        });
        if self
            .run_editor
            .as_ref()
            .is_some_and(|editor| editor.saving.is_some())
        {
            let result = self.finish_saving(ctx);
            self.show_saved(result);
        }
    }

    fn show_saved(&mut self, result: Result<(), String>) {
        if let Some(editor) = &mut self.run_editor {
            editor.closing &= result.is_ok() && editor.saving.is_none();
            editor.error = result.err();
        }
    }

    /// The tab with run configurations and run targets.
    pub(crate) fn runs_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let (Some(workspace), Some(mut editor)) = (&self.workspace, self.run_editor.take()) else {
            return;
        };
        let launcher = self.launcher(workspace);
        editor.poll(&launcher, ctx);
        let context = super::view::Shared {
            launcher: &launcher,
            environment: self.variables(),
            #[cfg(feature = "marketplace")]
            offers: self.marketplace.target_offers(&launcher.plugins),
            #[cfg(not(feature = "marketplace"))]
            offers: Vec::new(),
        };
        let action = editor.show(ui, &context);
        let action = action.and_then(|action| editor.act(action));
        self.run_editor = Some(editor);
        if let Some(action) = action {
            self.run_editor_action(action, &launcher, ctx);
        }
    }

    fn run_editor_action(&mut self, action: Action, launcher: &Launcher, ctx: &Context) {
        match action {
            Action::Save => self.save_runs(Then::Stay, ctx),
            Action::Run(index) => {
                let Some(editor) = &self.run_editor else {
                    return;
                };
                let Some(chosen) = editor.drafts.get(index).map(Chosen::of) else {
                    return;
                };
                if editor.dirty() {
                    self.save_runs(Then::Run(chosen), ctx);
                } else {
                    self.run_chosen(&chosen, ctx);
                }
            }
            Action::Close { save: true } => {
                if let Some(editor) = &mut self.run_editor {
                    editor.closing = false;
                }
                self.save_runs(Then::Close, ctx);
            }
            Action::Close { save: false } => self.run_editor = None,
            Action::Check(id) => self.ask_target(&id, launcher, |look, launcher| {
                look.check_again(&id, launcher, ctx);
            }),
            Action::Ask(id, triggers) => {
                for trigger in triggers {
                    self.ask_target(&id, launcher, |look, launcher| {
                        look.ask(&id, launcher, trigger, ctx);
                    });
                }
            }
            Action::EnablePlugin(id) => self.enable_target_plugin(&id),
            Action::Plugins => self.open_preferences(Preferences::Plugins),
            #[cfg(feature = "marketplace")]
            Action::AllowPlugin(id) => self.allow_target_plugin(&id),
            #[cfg(feature = "marketplace")]
            Action::InstallPlugin(id) => self.install_target_plugin(&id),
            _ => {}
        }
    }

    fn run_chosen(&mut self, chosen: &Chosen, ctx: &Context) {
        let list = self.workspace.as_ref().map(|workspace| &workspace.runs);
        if let Some(index) = list.and_then(|list| chosen.position(list)) {
            self.choose_run(index);
            self.launch_config(RunTarget::Configured(index), ctx);
        }
    }

    fn ask_target(
        &mut self,
        id: &str,
        launcher: &Launcher,
        ask: impl FnOnce(&mut crate::run_targets::session::Look, Launcher),
    ) {
        if let Some(editor) = &mut self.run_editor {
            let launcher = editor.launcher(launcher);
            ask(editor.session.look_mut(id), launcher);
        }
    }

    /// Turns a plugin on again, or starts one that was stopped.
    fn enable_target_plugin(&mut self, id: &str) {
        #[cfg(feature = "marketplace")]
        if self.enable_marketplace_plugin(id) {
            return;
        }
        self.switch_bundled(id, true);
        self.save_preferences();
    }
}

#[cfg(test)]
mod tests;
