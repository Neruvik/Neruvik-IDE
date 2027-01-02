//! The debuggers of plugins: which ones there are, and how one of them starts a program.

use super::link;
use crate::run_targets::plugins::{Error, Plugins};
use crate::run_targets::process::{self, Program, Runnable, Stops};
use crate::run_targets::{Cancel, this_system};
use crate::{Context, workspace};
use neruvik_plugin_api::debuggers::{
    Debugger, Debuggers, Dialect, LIST, ListRequest, START, Start, StartRequest,
};
use neruvik_plugin_api::targets::{Command, Outcome, Probe, ProbeResult, Value as Variable};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use tempfile::TempDir;

/// How often a plugin may ask for more before it answers.
const MAX_ROUNDS: usize = 8;
/// The longest time for a probe, and for one that builds something.
const LONGEST: Duration = Duration::from_secs(30);
const LONGEST_EFFECT: Duration = Duration::from_hours(1);

/// A debugger and the plugin that has it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub plugin: String,
    /// The name of the plugin, for messages.
    pub name: String,
    pub debugger: Debugger,
}

type Answer = Result<Vec<Found>, String>;

/// What the plugins said. They are only asked when somebody wants to debug.
#[derive(Default)]
pub(crate) struct Known {
    plugins: Option<(Plugins, String)>,
    asking: Option<Receiver<Vec<Answer>>>,
    found: Vec<Found>,
    /// Why some of them did not answer.
    problems: Vec<String>,
}

impl Known {
    /// Asks the plugins, unless these have been asked.
    pub(crate) fn ask(&mut self, plugins: &Plugins, ctx: &Context) {
        let locale = rust_i18n::locale();
        let same =
            |(asked, language): &(Plugins, String)| asked.same(plugins) && *language == *locale;
        if self.plugins.as_ref().is_some_and(same) {
            return;
        }
        let (sender, answers) = mpsc::channel();
        *self = Self {
            plugins: Some((plugins.clone(), locale.to_string())),
            asking: Some(answers),
            ..Self::default()
        };
        let (plugins, ctx) = (plugins.clone(), ctx.clone());
        std::thread::spawn(move || {
            let able = plugins.iter().filter(|plugin| plugin.absence().is_none());
            let answers = able.map(|plugin| {
                let list = list(&plugins, &plugin.id);
                let found = |debugger| Found {
                    plugin: plugin.id.clone(),
                    name: plugin.name.clone(),
                    debugger,
                };
                list.map(|list| list.into_iter().map(found).collect())
                    .map_err(|error| error.message(&plugin.name))
            });
            let _ = sender.send(answers.collect());
            ctx.request_repaint();
        });
    }

    /// Takes the answers. True while they are awaited.
    pub(crate) fn poll(&mut self) -> bool {
        let Some(asking) = &self.asking else {
            return false;
        };
        match asking.try_recv() {
            Ok(answers) => {
                for answer in answers {
                    match answer {
                        Ok(found) => self.found.extend(found),
                        Err(problem) => self.problems.push(problem),
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
        self.asking = None;
        false
    }

    /// The debuggers with a page in the settings of the project.
    pub(crate) fn with_pages(&self) -> impl Iterator<Item = &Found> {
        let found = self.found.iter();
        found.filter(|found| found.debugger.setup.is_some())
    }

    /// The first debugger for a file.
    pub(crate) fn find(&self, file: &Path) -> Option<&Found> {
        let ending = file.extension()?.to_str()?.to_lowercase();
        let mut found = self.found.iter();
        found.find(|found| found.debugger.files.contains(&ending))
    }

    /// The first debugger for a project.
    pub(crate) fn find_project(&self, root: &Path) -> Option<&Found> {
        let has = |name: &String| root.join(name).is_file();
        let mut found = self.found.iter();
        found.find(|found| found.debugger.projects.iter().any(has))
    }

    /// The first debugger that waits for the programs of a project, or for those of the open file.
    pub(crate) fn find_listener(&self, open: Option<&Path>, root: &Path) -> Option<&Found> {
        let listens = |found: &&Found| found.debugger.listens.is_some();
        let has = |name: &String| root.join(name).is_file();
        let of_project = |found: &&Found| {
            let listens = found.debugger.listens.as_ref();
            listens.is_some_and(|listens| listens.projects.iter().any(has))
        };
        let of_file = open.and_then(|open| self.find(open)).filter(listens);
        of_file.or_else(|| self.found.iter().find(of_project))
    }

    /// Nobody has asked the plugins yet.
    pub(crate) fn is_new(&self) -> bool {
        self.plugins.is_none()
    }

    pub(crate) fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        self.problems.first().map(String::as_str)
    }

    /// The plugins that were asked.
    pub(super) fn plugins(&self) -> Plugins {
        let asked = self.plugins.as_ref();
        asked.map_or_else(Plugins::default, |(plugins, _)| plugins.clone())
    }
}

fn list(plugins: &Plugins, id: &str) -> Result<Vec<Debugger>, Error> {
    let request = ListRequest {
        locale: rust_i18n::locale().to_string(),
        os: Some(this_system().0),
    };
    let list: Debuggers = plugins.call(id, LIST, &request, &Cancel::default())?;
    if list.is_valid() {
        Ok(list.debuggers)
    } else {
        Err(Error::Crashed)
    }
}

/// What the editor and the thread that asks a plugin tell each other.
#[derive(Clone, Default)]
pub(super) struct Progress {
    pub cancel: Cancel,
    /// The program is being built.
    pub building: Arc<AtomicBool>,
}

/// An adapter that a plugin named, with a directory for what it builds.
pub(super) struct Prepared {
    pub tool: neruvik_debugger::Tool,
    pub arguments: Value,
    pub dialect: Dialect,
    /// It goes after the session.
    pub scratch: Option<TempDir>,
}

/// What a plugin is asked about.
pub(super) struct Asked<'a> {
    /// The open file.
    pub file: Option<&'a Path>,
    pub root: &'a Path,
    pub listen: Option<u16>,
    /// The key of the project, with `listen`.
    pub key: String,
    /// The adapter of the settings.
    pub adapter: Vec<String>,
}

/// Asks a plugin how to debug a file, or the project when none is open, and runs what it needs to know for that. The reason is for
/// the person.
pub(super) fn prepare(
    plugins: &Plugins,
    found: &Found,
    asked: Asked<'_>,
    progress: &Progress,
) -> Result<Prepared, String> {
    let cancel = &progress.cancel;
    let root = asked.root;
    let scratch = tempfile::Builder::new().prefix("neruvik-debug-").tempdir();
    let scratch = scratch.map_err(|error| error.to_string())?;
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let mut request = StartRequest {
        debugger: found.debugger.id.clone(),
        file: asked.file.map_or_else(String::new, text),
        root: text(root),
        os: Some(this_system().0),
        listen: asked.listen,
        key: asked.key,
        scratch: text(scratch.path()),
        adapter: asked.adapter,
        results: Vec::new(),
        locale: rust_i18n::locale().to_string(),
    };
    let crashed = || Error::Crashed.message(&found.name);
    for _ in 0..MAX_ROUNDS {
        let start: Result<Start, Error> = plugins.call(&found.plugin, START, &request, cancel);
        let start = start.map_err(|error| error.message(&found.name))?;
        if !start.is_valid() {
            return Err(crashed());
        }
        match start {
            Start::Failed { message } => return Err(message),
            Start::Launch {
                adapter,
                arguments,
                dialect,
            } => {
                return Ok(Prepared {
                    tool: tool(adapter, root),
                    arguments: Value::Object(arguments),
                    dialect,
                    scratch: Some(scratch),
                });
            }
            Start::Probes { probes } => {
                let builds = probes.iter().any(|probe| probe.effect);
                progress.building.store(builds, Ordering::Relaxed);
                for (id, outcome) in run(&probes, root, cancel) {
                    request.results.retain(|result| result.id != id);
                    request.results.push(ProbeResult { id, outcome });
                }
            }
        }
        if cancel.is_set() {
            return Err(Error::Cancelled.message(&found.name));
        }
    }
    Err(crashed())
}

fn variables(command: &Command) -> BTreeMap<String, String> {
    let variables = command.variables.iter().filter_map(|(name, value)| {
        let Variable::Text(text) = value else {
            return None;
        };
        Some((name.clone(), text.clone()))
    });
    variables.collect()
}

fn directory(command: &Command, root: &Path) -> PathBuf {
    let directory = command.directory.as_ref();
    directory.map_or_else(|| root.to_path_buf(), PathBuf::from)
}

fn tool(command: Command, root: &Path) -> neruvik_debugger::Tool {
    let (variables, directory) = (variables(&command), directory(&command, root));
    let program = std::iter::once(command.program).chain(command.args);
    link::tool(&program.collect::<Vec<_>>(), variables, directory)
}

/// Runs probes side by side.
pub(super) fn run(probes: &[Probe], root: &Path, cancel: &Cancel) -> Vec<(String, Outcome)> {
    let one = |probe: &Probe| {
        let mut command = workspace::tool(&probe.command.program);
        command
            .args(&probe.command.args)
            .envs(variables(&probe.command))
            .current_dir(directory(&probe.command, root));
        let program = Program {
            command,
            input: probe.command.input.clone(),
            utf16: probe.command.utf16,
            tail: probe.tail,
        };
        let longest = if probe.effect {
            LONGEST_EFFECT
        } else {
            LONGEST
        };
        let timeout = Duration::from_millis(probe.timeout_ms).min(longest);
        let runnable = Runnable {
            program,
            stops: Stops::default(),
        };
        (
            probe.id.clone(),
            process::capture(runnable, timeout, cancel),
        )
    };
    let tools = workspace::tools_dir();
    std::thread::scope(|scope| {
        let running: Vec<_> = probes
            .iter()
            .map(|probe| {
                let tools = tools.clone();
                scope.spawn(move || {
                    workspace::set_tools_dir(tools);
                    one(probe)
                })
            })
            .collect();
        running
            .into_iter()
            .filter_map(|thread| thread.join().ok())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_run_side_by_side_in_the_project() {
        let root = std::env::temp_dir();
        let probes = [
            Probe::new("there", Command::new("cargo").arg("--version")),
            Probe::new("gone", Command::new("neruvik-no-such-program")),
        ];
        let results = run(&probes, &root, &Cancel::default());
        let output = results[0].1.output().unwrap_or_default();
        assert!(output.starts_with("cargo "), "{results:?}");
        assert_eq!(results[1], ("gone".to_owned(), Outcome::NotFound));
    }

    #[test]
    fn a_file_gets_the_first_debugger_with_its_ending() {
        let found = |plugin: &str, files: &[&str]| Found {
            plugin: plugin.into(),
            name: plugin.into(),
            debugger: Debugger {
                id: "one".into(),
                name: "One".into(),
                files: files.iter().map(|file| (*file).to_owned()).collect(),
                ..Debugger::default()
            },
        };
        let known = Known {
            found: vec![found("a", &["rb"]), found("b", &["go", "rb"])],
            ..Known::default()
        };
        let plugin = |file: &str| known.find(Path::new(file)).map(|found| &*found.plugin);
        assert_eq!(plugin("x/a.RB"), Some("a"));
        assert_eq!(plugin("main.go"), Some("b"));
        assert_eq!(plugin("rb"), None);

        let project = tempfile::tempdir().expect("a directory");
        let mut rust = found("c", &[]);
        rust.debugger.projects = vec!["Cargo.toml".into()];
        let known = Known {
            found: vec![rust],
            ..Known::default()
        };
        assert_eq!(known.find_project(project.path()), None);
        std::fs::write(project.path().join("Cargo.toml"), "").expect("a file");
        let found = known.find_project(project.path());
        assert_eq!(found.map(|found| &*found.plugin), Some("c"));
    }
}
