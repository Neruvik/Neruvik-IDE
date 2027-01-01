//! Run targets: named places of a project in which its configurations run.
//!
//! Only this computer is built in. Every other kind comes from a plugin with the capability
//! `neruvik.run-targets.v1`, which describes the settings of a target and answers with commands.
//! [`engine`] turns a program into the command to run on this computer, for run configurations,
//! the fix loop and anything else that starts programs of the project.

pub(crate) mod engine;
pub(crate) mod paths;
pub(crate) mod plugins;
pub(crate) mod process;
pub(crate) mod session;
mod storage;

pub(crate) use storage::{Secrets, Storage};

use crate::workspace::{self, Prepared, Step, Work};
use engine::{Engine, Failure, Host, Invocation};
use neruvik_plugin_api::targets::{Form, Os, PathPair, Store};
use plugins::Plugins;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The system that plugins are told this computer has, and the directory of the project that a
/// pretended one has instead of the real one.
///
/// QA and tests can pretend to be on another system, to see what a plugin shows there. Release
/// builds, which people use, cannot.
pub(crate) fn this_system() -> (Os, Option<String>) {
    let real = match std::env::consts::OS {
        "macos" => Os::Macos,
        "windows" => Os::Windows,
        _ => Os::Linux,
    };
    if !cfg!(any(test, debug_assertions)) {
        return (real, None);
    }
    // A scenario leaves the file among its stand-ins, which every thread of its work knows; a
    // person who drives the real window sets the variables.
    let file =
        workspace::tools_dir().and_then(|dir| std::fs::read_to_string(dir.join(SYSTEM)).ok());
    let (system, root) = match &file {
        Some(text) => {
            let mut lines = text.lines().map(str::to_owned);
            (lines.next(), lines.next())
        }
        None => (
            std::env::var("NERUVIK_QA_OS").ok(),
            std::env::var("NERUVIK_QA_ROOT").ok(),
        ),
    };
    let system = match system.as_deref() {
        Some("linux") => Os::Linux,
        Some("macos") => Os::Macos,
        Some("windows") => Os::Windows,
        _ => real,
    };
    (system, root.filter(|root| !root.is_empty()))
}

/// The home directory of the person, or that of a scenario, which never reads the real one.
pub(crate) fn this_home() -> Option<PathBuf> {
    if cfg!(any(test, debug_assertions))
        && let Some(dir) = workspace::tools_dir()
    {
        return Some(dir.join(HOME));
    }
    std::env::home_dir()
}

/// The directory among the stand-ins of a scenario that is its home directory.
pub(crate) const HOME: &str = "home";

/// The file among the stand-ins of a scenario that names the system to pretend and, on its second
/// line, the directory of the project there.
pub(crate) const SYSTEM: &str = "system";

/// A target as the project's configuration has it. Values of one computer and secrets are never
/// here; what this version does not know is kept.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Saved {
    pub id: String,
    pub name: String,
    pub plugin: String,
    pub kind: String,
    /// Shown when the plugin is not there.
    pub kind_name: String,
    pub settings: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathPair>,
    #[serde(flatten)]
    pub rest: BTreeMap<String, serde_json::Value>,
}

/// What this computer knows about a target.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Local {
    pub values: BTreeMap<String, String>,
    /// The fields with a secret in the credential store.
    pub secrets: BTreeSet<String>,
}

/// A target with the values that only this computer has.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Target {
    pub saved: Saved,
    pub local: Local,
}

impl Target {
    /// The values of all fields that are not secret. Those of this computer come first.
    pub(crate) fn settings(&self) -> BTreeMap<String, String> {
        let mut settings = self.saved.settings.clone();
        settings.extend(self.local.values.clone());
        settings.retain(|field, _| !self.local.secrets.contains(field));
        settings
    }

    /// The fields that this computer keeps, but whose value only the project's file has, with
    /// their labels. Someone else can have written it, so it only counts once the person has
    /// accepted it: a plugin could connect to an address in it. `form` says where fields are kept.
    pub(crate) fn proposed(&self, form: &Form) -> Vec<Proposed> {
        let settings = self.saved.settings.iter();
        let proposed = settings.filter(|(field, value)| {
            !value.is_empty()
                && form.store(field) == Store::Computer
                && !self.local.values.contains_key(*field)
        });
        proposed
            .map(|(field, value)| Proposed {
                field: field.clone(),
                label: label(form, field),
                value: value.clone(),
            })
            .collect()
    }
}

/// A value that the project's file has for a field of this computer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Proposed {
    pub field: String,
    pub label: String,
    pub value: String,
}

/// What the person sees beside a field of a form.
fn label(form: &Form, field: &str) -> String {
    let sections = form.view.iter().flat_map(|view| &view.sections);
    let label = sections
        .flat_map(|section| {
            section
                .controls
                .iter()
                .map(move |control| (section, control))
        })
        .find(|(_, control)| control.id == field)
        .and_then(|(section, control)| {
            let own = control.field().map(|field| field.label.as_str());
            // The title of a section with several of them names none.
            let title = (section.controls.len() == 1).then_some(section.title.as_str());
            own.filter(|label| !label.is_empty()).or(title)
        });
    let label = label.filter(|label| !label.is_empty());
    label.unwrap_or(field).to_owned()
}

/// All that a program in a target depends on, as a text to compare: the target itself, if `own`,
/// and those that it can run through. Which setting names another target is for its plugin to
/// say, so every one with the ID of a target counts.
pub(crate) fn depends(targets: &[Target], id: &str, own: bool) -> String {
    let named = |target: &Target| -> Vec<&Target> {
        let settings = target.settings();
        let names = |other: &&Target| settings.values().any(|value| *value == other.saved.id);
        targets.iter().filter(names).collect()
    };
    let mut found: Vec<&Target> = targets.iter().filter(|it| it.saved.id == id).collect();
    let mut next = 0;
    while let Some(target) = found.get(next) {
        for other in named(target) {
            if !found.iter().any(|known| known.saved.id == other.saved.id) {
                found.push(other);
            }
        }
        next += 1;
    }
    let through: Vec<_> = found
        .iter()
        .skip(1)
        .map(|it| (&it.saved, &it.local))
        .collect();
    let own = found
        .first()
        .filter(|_| own)
        .map(|target| target.settings());
    serde_json::json!([own, through]).to_string()
}

/// Where the project is in a target.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Known {
    /// For a [`paths::PathMap`].
    pub pairs: Vec<PathPair>,
    /// Where a program starts for the project's directory. It can be another place than the
    /// project, so it is not a pair.
    pub root: Option<String>,
}

/// Tells work on other threads to end. It stays set.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Everything needed to run a program in a target, for a thread of its own.
#[derive(Clone)]
pub(crate) struct Launcher {
    pub root: PathBuf,
    pub targets: Vec<Target>,
    pub plugins: Plugins,
    pub secrets: Secrets,
    /// Secrets typed in the editor and not saved yet.
    pub typed: Typed,
}

/// A secret, which no message or log can show by accident.
#[derive(Clone, PartialEq)]
pub(crate) struct Secret(String);

impl Secret {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }

    /// The text itself, for the credential store and the environment of a process.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Secret(…)")
    }
}

/// Secrets that are not saved yet, by target and field. None removes the one that is kept.
pub(crate) type Typed = BTreeMap<(String, String), Option<Secret>>;

impl Launcher {
    /// For programs that only run on this computer.
    pub(crate) fn local(root: &std::path::Path) -> Self {
        Self {
            root: root.to_path_buf(),
            targets: Vec::new(),
            plugins: Plugins::default(),
            secrets: Secrets::default(),
            typed: Typed::new(),
        }
    }

    /// Why a target cannot be used, as far as this is known without asking its plugin.
    pub(crate) fn problem(&self, id: &str) -> Option<String> {
        let Some(target) = self.targets.iter().find(|target| target.saved.id == id) else {
            return Some(t!("targets.error.missing").into_owned());
        };
        let problem = self.plugins.problem(&target.saved)?;
        Some(format!("{}: {problem}", target.saved.name))
    }

    /// The engine for work that may start what the target needs, or only looks.
    pub(crate) fn engine<'a>(&'a self, host: &'a dyn Host, effects: bool) -> Engine<'a> {
        Engine::new(&self.root, &self.targets, host, effects)
    }

    /// The host that asks the real plugins and starts real programs.
    pub(crate) fn host(&self, cancel: Cancel) -> plugins::Real {
        plugins::Real::new(self, cancel)
    }

    /// The pairs of paths that hold for a target now, and where programs start there. It asks the
    /// plugin and can take long, so it is for a thread of its own; nothing is started for it.
    ///
    /// The project's file can come from another computer. So of the pairs that are saved only those
    /// that a person wrote count, and the plugin says the others anew. What it said before is used
    /// when it cannot tell.
    pub(crate) fn paths(&self, id: &str, cancel: &Cancel) -> Known {
        let host = self.host(cancel.clone());
        self.engine(&host, false).paths(id)
    }

    /// The step of a job that runs a program in a target. The plugins are asked, and what they
    /// need is run, on the thread of the job.
    pub(crate) fn step(&self, id: &str, invocation: Invocation) -> Step {
        let (launcher, id) = (self.clone(), id.to_owned());
        Step {
            label: None,
            work: Work::Prepare(Box::new(move |cancel| {
                let host = launcher.host(cancel.clone());
                let ready = launcher.engine(&host, true).prepare(&id, &invocation)?;
                let target = launcher.targets.iter().find(|target| target.saved.id == id);
                let name = target.map_or_else(String::new, |target| target.saved.name.clone());
                Ok(Prepared {
                    label: crate::runs::command_line(&ready.display),
                    program: ready.program,
                    stops: ready.stops,
                    exits: ready
                        .exits
                        .into_iter()
                        .map(|known| known.told(&name))
                        .collect(),
                    target: name,
                })
            })),
        }
    }
}

impl From<Failure> for crate::workspace::JobResult {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Stopped => Self::Stopped,
            Failure::Waiting(_) | Failure::Failed { .. } => Self::NotStarted(failure.to_string()),
        }
    }
}

#[cfg(test)]
mod tests;
