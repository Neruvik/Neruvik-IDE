//! What the tab with run configurations and run targets edits, and how it is saved.

use super::{TEMPLATES, make_targets, template_name, validate};
use crate::preferences::Page as Preferences;
use crate::run_targets::session::Session;
use crate::run_targets::{Launcher, Saved, Target, Typed};
use crate::workspace::{self, RunConfig};
use crate::{App, Context, RunTarget, Workspace, tools};
use egui::Ui;
use neruvik_plugin_api::targets::{Form, Kind, PathPair, Store};
use std::collections::BTreeSet;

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
    /// The pair that it replaces.
    pub index: Option<usize>,
    pub project: String,
    pub target: String,
    pub refused: bool,
}

pub(crate) struct Editor {
    pub drafts: Vec<RunConfig>,
    pub saved: Vec<RunConfig>,
    pub targets: Vec<Target>,
    pub saved_targets: Vec<Target>,
    pub page: Page,
    pub error: Option<String>,
    /// The targets of the project's Makefile.
    pub(super) make: Vec<String>,
    /// Secrets typed and not saved yet. An empty one is removed.
    pub(super) typed: Typed,
    /// Pairs of paths that the plugins found last, by target.
    found: std::collections::BTreeMap<String, Vec<PathPair>>,
    pub(super) path: Option<PathDraft>,
    /// A field was typed in at this time, and the plugin has not heard of it.
    pub(super) typing: Option<(String, String, f64)>,
    pub session: Session,
    /// The tab is being closed with unsaved changes.
    pub closing: bool,
}

/// What the person did in the tab.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    Open(Page),
    Template(usize),
    Duplicate(usize),
    DeleteConfig(usize),
    Discard,
    Save,
    /// Saves and runs the configuration.
    Run(usize),
    /// A new target of this plugin and kind.
    Add(String, Box<Kind>),
    DeleteTarget(String),
    Check(String),
    /// A button of the target's form, or the offer of a failed check.
    Form(String, String),
    /// A field changed; the plugin describes the form again.
    Changed(String, String),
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

fn unique_name<'a>(taken: &(impl Iterator<Item = &'a str> + Clone), base: &str) -> String {
    let fallback = t!("runs.new_name");
    let base = if base.trim().is_empty() {
        &*fallback
    } else {
        base.trim()
    };
    // Among one more candidates than there are names, at least one is free.
    (1..=taken.clone().count() + 1)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base} {n}")
            }
        })
        .find(|name| taken.clone().all(|other| other != name))
        .unwrap_or_default()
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

/// Moves values that the project's file should not have to where their fields are kept. What the
/// plugin does not know stays as it is.
fn settle(target: &mut Target, form: &Form) {
    for (field, store) in &form.stores {
        if let Some(value) = target.saved.settings.get(field).cloned() {
            let known = target.local.values.get(field).cloned();
            match store {
                Store::Project => {}
                Store::Computer => put(target, field, known.unwrap_or(value), *store),
                Store::Secret => put(target, field, value, *store),
            }
        }
    }
}

impl Editor {
    fn new(workspace: &Workspace, targets: &[Target], selected: usize) -> Self {
        let page = if workspace.runs.is_empty() {
            Page::Local
        } else {
            Page::Config(selected.min(workspace.runs.len() - 1))
        };
        Self {
            drafts: workspace.runs.clone(),
            saved: workspace.runs.clone(),
            targets: targets.to_vec(),
            saved_targets: targets.to_vec(),
            page,
            error: None,
            make: make_targets(workspace.root()),
            typed: Typed::new(),
            found: std::collections::BTreeMap::new(),
            path: None,
            typing: None,
            session: Session::default(),
            closing: false,
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.drafts != self.saved || self.targets != self.saved_targets || !self.typed.is_empty()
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
                if value.is_empty() {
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

    /// The targets that a program of this one goes through, as far as the kinds are known: this
    /// one first.
    pub(super) fn way(&self, id: &str) -> Vec<&Target> {
        let mut way: Vec<&Target> = Vec::new();
        let mut next = Some(id.to_owned());
        while let Some(target) = next.and_then(|id| self.target(&id)) {
            if way.contains(&target) {
                break;
            }
            way.push(target);
            let field = self
                .session
                .kind(target)
                .and_then(|kind| kind.through_field.clone());
            next = field.and_then(|field| target.settings().remove(&field));
        }
        way
    }

    /// Sets the value of a field of a target's form.
    pub(super) fn set(&mut self, id: &str, field: &str, value: String) {
        let store = self
            .session
            .look(id)
            .and_then(|look| look.form.as_ref()?.stores.get(field))
            .copied()
            .unwrap_or_default();
        if store == Store::Secret {
            self.typed.insert((id.into(), field.into()), value.clone());
        }
        if let Some(target) = self.target_mut(id) {
            put(target, field, value, store);
        }
    }

    /// Takes the answers of plugins into the drafts.
    fn poll(&mut self, base: &Launcher, ctx: &Context) {
        for id in self.session.poll(&base.plugins, ctx) {
            let Some(form) = self.session.look(&id).and_then(|look| look.form.clone()) else {
                continue;
            };
            self.adopt(&id, &form);
            let launcher = self.launcher(base);
            self.session.look_mut(&id).check(&id, launcher, false, ctx);
        }
        // Pairs of paths can change with any answer, not only with those that lead to a check.
        let forms: Vec<_> = self
            .targets
            .iter()
            .filter_map(|target| {
                let look = self.session.look(&target.saved.id)?;
                (!look.loading()).then_some(())?;
                Some((target.saved.id.clone(), look.form.as_ref()?.paths.clone()))
            })
            .collect();
        for (id, paths) in forms {
            self.adopt_paths(&id, paths);
        }
    }

    /// The first form of a new target gives its fields the values that the plugin starts with.
    fn adopt(&mut self, id: &str, form: &Form) {
        use neruvik_plugin_api::ui::ControlKind;
        if self
            .saved_targets
            .iter()
            .any(|target| target.saved.id == id)
        {
            return;
        }
        let Some(target) = self.target_mut(id) else {
            return;
        };
        let known = target.settings();
        let sections = form.view.iter().flat_map(|view| &view.sections);
        for control in sections.flat_map(|section| &section.controls) {
            let (ControlKind::Text { initial, .. } | ControlKind::Select { initial, .. }) =
                &control.kind
            else {
                continue;
            };
            let store = form.stores.get(&control.id).copied().unwrap_or_default();
            if !initial.is_empty() && !known.contains_key(&control.id) && store != Store::Secret {
                put(target, &control.id, initial.clone(), store);
            }
        }
    }

    /// Takes the pairs of paths that a plugin found when they are new: those of a target that was
    /// just added, or after its settings changed. What the person wrote stays.
    fn adopt_paths(&mut self, id: &str, paths: Vec<PathPair>) {
        let new = !self
            .saved_targets
            .iter()
            .any(|target| target.saved.id == id);
        let before = self.found.insert(id.to_owned(), paths.clone());
        let changed = before.map_or(new, |before| before != paths);
        if !changed {
            return;
        }
        if let Some(target) = self.target_mut(id) {
            let own = &mut target.saved.paths;
            own.retain(|pair| pair.origin.is_empty());
            for pair in paths {
                if !own.iter().any(|own| own.project == pair.project) {
                    own.push(pair);
                }
            }
        }
    }

    fn add_config(&mut self, config: RunConfig, at: usize) {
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
    fn act(&mut self, action: Action) -> Option<Action> {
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
                self.add_config(config, self.drafts.len());
            }
            Action::Duplicate(index) => {
                let mut copy = self.drafts.get(index)?.clone();
                let names = self.drafts.iter().map(|config| config.name.as_str());
                copy.name = unique_name(&names, &copy.name);
                self.add_config(copy, index + 1);
            }
            Action::DeleteConfig(index) => {
                if index < self.drafts.len() {
                    self.drafts.remove(index);
                }
                self.page = match self.drafts.len() {
                    0 => Page::Local,
                    left => Page::Config(index.min(left - 1)),
                };
            }
            Action::Discard => {
                self.drafts.clone_from(&self.saved);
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
            Action::DeleteTarget(id) => self.delete_target(&id),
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
    }

    /// Whether the tab has changes that are not saved.
    pub(crate) fn runs_dirty(&self) -> bool {
        self.run_editor.as_ref().is_some_and(Editor::dirty)
    }

    /// Closes the tab, or asks first when it has unsaved changes.
    pub(crate) fn close_run_editor(&mut self) {
        match &mut self.run_editor {
            Some(editor) if editor.dirty() => editor.closing = true,
            _ => self.run_editor = None,
        }
    }

    pub(crate) fn save_run_configurations(&mut self) -> Result<(), String> {
        let (Some(workspace), Some(editor)) = (&mut self.workspace, &mut self.run_editor) else {
            return Ok(());
        };
        if let Err((index, message)) = validate(&editor.drafts) {
            editor.page = Page::Config(index);
            return Err(message);
        }
        if let Err((id, message)) = validate_targets(&editor.targets) {
            editor.page = Page::Target(id);
            return Err(message);
        }
        let root = workspace.root().to_path_buf();
        let mut targets = editor.targets.clone();
        for target in &mut targets {
            let look = editor.session.look(&target.saved.id);
            if let Some(form) = look.and_then(|look| look.form.as_ref()) {
                settle(target, form);
            }
        }
        for ((id, field), value) in &editor.typed {
            let value = (!value.is_empty()).then_some(value.as_str());
            self.target_storage.secrets.write(&root, id, field, value)?;
            if let Some(target) = targets.iter_mut().find(|target| target.saved.id == *id) {
                if value.is_some() {
                    target.local.secrets.insert(field.clone());
                } else {
                    target.local.secrets.remove(field);
                }
            }
        }
        self.target_storage.save(&root, &targets)?;
        let current = workspace
            .runs
            .get(self.task)
            .map(|config| config.name.clone());
        let mut settings = workspace.settings.clone();
        if editor.drafts != editor.saved {
            // Saving a target alone does not fix the configurations found in the project.
            settings.run_configurations = editor.drafts.clone();
        }
        settings.run_targets = targets.iter().map(|target| target.saved.clone()).collect();
        workspace::write_json(&root.join(".neruvik/config.json"), &settings)
            .map_err(|error| error.to_string())?;
        workspace.settings = settings;
        workspace.runs = editor.drafts.clone();
        editor.saved = editor.drafts.clone();
        editor.targets.clone_from(&targets);
        let before = std::mem::replace(&mut editor.saved_targets, targets.clone());
        editor.typed.clear();
        self.run_targets = targets;
        let selected = match editor.page {
            Page::Config(index) => index,
            _ => self.task,
        };
        self.task = current
            .and_then(|name| workspace.runs.iter().position(|config| config.name == name))
            .unwrap_or(selected.min(workspace.runs.len().saturating_sub(1)));
        self.persist_session();
        for target in &before {
            let gone = !self
                .run_targets
                .iter()
                .any(|kept| kept.saved.id == target.saved.id);
            for field in target.local.secrets.iter().filter(|_| gone) {
                let secrets = &self.target_storage.secrets;
                secrets.write(&root, &target.saved.id, field, None)?;
            }
        }
        self.status = t!("runs.status.saved").into_owned();
        Ok(())
    }

    /// Saves the drafts; whether it worked. The tab shows why not.
    fn save_runs(&mut self) -> bool {
        let result = self.save_run_configurations();
        let saved = result.is_ok();
        if let Some(editor) = &mut self.run_editor {
            editor.error = result.err();
        }
        saved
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
            running: self.execution.active.is_some(),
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
            Action::Save => {
                self.save_runs();
            }
            Action::Run(index) => {
                let clean = self
                    .run_editor
                    .as_ref()
                    .is_some_and(|editor| !editor.dirty());
                if clean || self.save_runs() {
                    self.task = index;
                    self.persist_session();
                    self.launch_config(RunTarget::Configured(index), ctx);
                }
            }
            Action::Close { save } => {
                if !save || self.save_runs() {
                    self.run_editor = None;
                } else if let Some(editor) = &mut self.run_editor {
                    editor.closing = false;
                }
            }
            Action::Check(id) => self.ask_target(&id, launcher, |look, launcher| {
                look.check(&id, launcher, true, ctx);
            }),
            Action::Form(id, button) => self.ask_target(&id, launcher, |look, launcher| {
                look.ask(&id, launcher, (None, Some(button)), ctx);
            }),
            Action::Changed(id, field) => self.ask_target(&id, launcher, |look, launcher| {
                look.ask(&id, launcher, (Some(field), None), ctx);
            }),
            Action::EnablePlugin(id) => self.enable_target_plugin(&id),
            Action::Plugins => self.open_preferences(Preferences::Plugins),
            #[cfg(feature = "marketplace")]
            Action::AllowPlugin(id) => self.allow_target_plugin(&id),
            #[cfg(feature = "marketplace")]
            Action::InstallPlugin(id) => self.install_target_plugin(&id),
            _ => {}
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

    /// Turns a plugin on again in this project.
    fn enable_target_plugin(&mut self, id: &str) {
        #[cfg(feature = "marketplace")]
        if self.enable_marketplace_plugin(id) {
            return;
        }
        self.set_target_plugin(id, true);
    }

    /// Turns a plugin with run targets on or off in this project.
    pub(crate) fn set_target_plugin(&mut self, id: &str, enabled: bool) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let disabled = &mut workspace.settings.disabled_plugins;
        disabled.retain(|other| other != id);
        if !enabled {
            disabled.push(id.to_owned());
        }
        self.target_plugins.configure(disabled);
        let path = workspace.root().join(".neruvik/config.json");
        if let Err(error) = workspace::write_json(&path, &workspace.settings) {
            self.status = error.to_string();
        }
    }
}

#[cfg(test)]
mod tests;
