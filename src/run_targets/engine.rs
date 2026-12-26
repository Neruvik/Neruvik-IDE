//! Turns a program for a target into the command to run on this computer.
//!
//! A target can run through another one. Its plugin makes a command for the place of that other
//! target, whose plugin wraps it in turn, until the command is one for this computer. What a
//! plugin asks to run first, and the commands that stop a program, go the same way.

use super::process::{Program, Runnable, Stop, Stops};
use super::{Target, plugins::Error as PluginError};
use crate::workspace;
use neruvik_plugin_api::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Directory, Exit, Form, FormRequest,
    Kind, Launch, Offer, Outcome, Place, Probe, ProbeResult, Target as Request, Value,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How many targets a program may run through.
pub(crate) const MAX_DEPTH: usize = 8;
/// How many times a plugin may ask for probes before it answers.
const MAX_ROUNDS: usize = 8;
/// How long all the probes for one program may take.
const MAX_TIME: Duration = Duration::from_mins(10);
const SHORTEST: Duration = Duration::from_millis(100);
const LONGEST: Duration = Duration::from_secs(30);
/// Starting services can include downloading them.
const LONGEST_EFFECT: Duration = Duration::from_mins(5);

/// Asks plugins, runs commands and reads secrets for an [`Engine`].
pub(crate) trait Host {
    fn kinds(&self, plugin: &str) -> Result<Vec<Kind>, PluginError>;
    fn form(&self, plugin: &str, request: &FormRequest) -> Result<Form, PluginError>;
    fn check(&self, plugin: &str, request: &CheckRequest) -> Result<Check, PluginError>;
    fn command(&self, plugin: &str, request: &CommandRequest) -> Result<CommandReply, PluginError>;
    /// Runs commands side by side, each with its deadline, and gives their outcomes in order.
    fn run(&self, commands: Vec<(Runnable, Duration)>) -> Vec<Outcome>;
    fn secret(&self, target: &str, field: &str) -> Result<String, String>;
    fn cancelled(&self) -> bool;
}

/// A program of the project to run.
#[derive(Clone, Debug)]
pub(crate) struct Invocation {
    pub program: String,
    pub args: Vec<String>,
    pub directory: Directory,
    pub variables: BTreeMap<String, String>,
}

/// Why a program was not started.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Failure {
    /// The person stopped it.
    Stopped,
    Failed {
        /// The name of the target whose step failed.
        name: String,
        message: String,
        offer: Option<Offer>,
        /// The plugin refused the settings, so other settings can help.
        refused: bool,
    },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped => out.write_str(&t!("job.stopped")),
            Self::Failed { name, message, .. } if name.is_empty() => out.write_str(message),
            Self::Failed { name, message, .. } => write!(out, "{name}: {message}"),
        }
    }
}

/// A command for this computer.
pub(crate) struct Ready {
    pub program: Program,
    /// The program and arguments to show.
    pub display: Vec<String>,
    /// The commands that end it, that of the farthest target first.
    pub stops: Stops,
    /// What its exit codes mean. A target farther away explains a code before a closer one.
    pub exits: Vec<Exit>,
}

/// Results of probes that only read, by the target, what it runs through, and the command.
pub(crate) type Cache = Arc<Mutex<BTreeMap<String, Outcome>>>;

/// The way of a command: its target first, and the one closest to this computer last.
type Chain<'a> = [&'a Target];

/// What a plugin answered to a call that may need probes.
enum Answer<T> {
    Probes(Vec<Probe>),
    Done(T),
}

/// What probes may do for a question.
#[derive(Clone, Copy)]
struct Rules {
    /// They may change something.
    effects: bool,
    /// One that cannot be run is a result for the plugin, not the end: a form is there to repair
    /// the settings.
    lenient: bool,
}

impl Rules {
    fn strict(effects: bool) -> Self {
        Self {
            effects,
            lenient: false,
        }
    }
}

pub(crate) struct Engine<'a> {
    root: &'a Path,
    targets: &'a [Target],
    host: &'a dyn Host,
    /// Whether probes may change anything.
    effects: bool,
    pub cache: Cache,
    kinds: RefCell<BTreeMap<String, Vec<Kind>>>,
    started: Instant,
}

/// The state of one step on the way to a target.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum StepState {
    #[default]
    Unknown,
    Checking,
    Ok(String),
    Failed(Failure),
    /// A step before it failed.
    Skipped,
}

impl<'a> Engine<'a> {
    pub(crate) fn new(
        root: &'a Path,
        targets: &'a [Target],
        host: &'a dyn Host,
        effects: bool,
    ) -> Self {
        Self {
            root,
            targets,
            host,
            effects,
            cache: Cache::default(),
            kinds: RefCell::default(),
            started: Instant::now(),
        }
    }

    /// The command for this computer that runs a program in a target.
    pub(crate) fn prepare(&self, id: &str, invocation: &Invocation) -> Result<Ready, Failure> {
        let chain = self.chain(id)?;
        self.wrap(&chain, invocation, true)
    }

    fn chain(&self, id: &str) -> Result<Vec<&'a Target>, Failure> {
        match self.way(id) {
            (chain, None) => Ok(chain),
            (_, Some((_, failure))) => Err(failure),
        }
    }

    /// The way to a target as far as it goes. When it is broken, the place of the target at
    /// fault on it, and why.
    fn way(&self, id: &str) -> (Vec<&'a Target>, Option<(usize, Failure)>) {
        let mut chain: Vec<&'a Target> = Vec::new();
        let mut next = id.to_owned();
        loop {
            // A target that is not there is the fault of the one that runs through it.
            let last = chain.len().saturating_sub(1);
            let name = chain.last().map_or("", |target| &target.saved.name);
            let find = |target: &&Target| target.saved.id == next;
            let Some(target) = self.targets.iter().find(find) else {
                let failure = failed(name, t!("targets.error.missing"));
                return (chain, Some((last, failure)));
            };
            if chain.iter().any(|link| link.saved.id == next) {
                let failure = failed(name, t!("targets.error.cycle"));
                return (chain, Some((last, failure)));
            }
            if chain.len() == MAX_DEPTH {
                let failure = failed(name, t!("targets.error.depth", count = MAX_DEPTH));
                return (chain, Some((last, failure)));
            }
            chain.push(target);
            let through = match self.kind(target) {
                Ok(kind) => kind.through_field,
                Err(failure) => {
                    let step = chain.len() - 1;
                    return (chain, Some((step, failure)));
                }
            };
            let through = through.and_then(|field| target.settings().remove(&field));
            match through.filter(|id| !id.is_empty()) {
                Some(through) => next = through,
                None => return (chain, None),
            }
        }
    }

    fn kind(&self, target: &Target) -> Result<Kind, Failure> {
        let saved = &target.saved;
        let mut known = self.kinds.borrow_mut();
        if !known.contains_key(&saved.plugin) {
            let kinds = self
                .host
                .kinds(&saved.plugin)
                .map_err(|error| self.plugin_failure(target, &error))?;
            known.insert(saved.plugin.clone(), kinds);
        }
        let kinds = &known[&saved.plugin];
        let kind = kinds.iter().find(|kind| kind.id == saved.kind);
        let kind = kind.ok_or_else(|| {
            let message = t!("targets.error.kind_gone", kind = saved.kind_name);
            failed(&saved.name, message)
        })?;
        match &kind.unavailable {
            Some(reason) => Err(failed(&saved.name, reason.as_str())),
            None => Ok(kind.clone()),
        }
    }

    fn plugin_failure(&self, target: &Target, error: &PluginError) -> Failure {
        if self.host.cancelled() {
            return Failure::Stopped;
        }
        Failure::Failed {
            name: target.saved.name.clone(),
            message: error.message(&target.saved.kind_name),
            offer: None,
            refused: matches!(error, PluginError::Refused(_)),
        }
    }

    /// Where the commands of the first target of the chain run.
    fn place(&self, chain: &Chain<'_>) -> Place {
        let Some(next) = chain.get(1) else {
            let (os, root) = super::this_system();
            return Place {
                root: root.or_else(|| Some(self.root.to_string_lossy().into_owned())),
                os: Some(os),
                home: std::env::home_dir().map(|home| home.to_string_lossy().into_owned()),
            };
        };
        let whole = |project: &str| matches!(project, "" | ".");
        let mut paths = next.saved.paths.iter();
        Place {
            root: paths
                .find(|pair| whole(&pair.project))
                .map(|pair| pair.target.clone()),
            ..Place::default()
        }
    }

    /// Asks a plugin about the first target of the chain until it needs no more probes. `shown`
    /// is called with the answers on the way.
    fn ask<T>(
        &self,
        chain: &Chain<'_>,
        rules: Rules,
        mut call: impl FnMut(&str, Request) -> Result<Answer<T>, PluginError>,
    ) -> Result<T, Failure> {
        let target = chain[0];
        let name = &target.saved.name;
        let mut request = Self::request(target, self.place(chain));
        let mut answered: Vec<Probe> = Vec::new();
        for _ in 0..=MAX_ROUNDS {
            if self.host.cancelled() {
                return Err(Failure::Stopped);
            }
            let answer = call(&target.saved.plugin, request.clone())
                .map_err(|error| self.plugin_failure(target, &error))?;
            let mut probes = match answer {
                Answer::Done(done) => return Ok(done),
                Answer::Probes(probes) => probes,
            };
            probes.retain(|probe| !answered.contains(probe));
            if probes.is_empty() || self.started.elapsed() > MAX_TIME {
                break;
            }
            if !rules.effects && probes.iter().any(|probe| probe.effect) {
                return Err(failed(name, t!("targets.error.effect")));
            }
            let results = self.run_probes(chain, &probes, rules.lenient)?;
            if probes.iter().any(|probe| probe.effect) {
                // What was read before something changed is old, and may be asked again.
                answered.retain(|probe| probe.effect);
                let kept =
                    |result: &ProbeResult| answered.iter().any(|probe| probe.id == result.id);
                request.results.retain(kept);
            }
            for (probe, outcome) in results {
                request.results.retain(|result| result.id != probe.id);
                request.results.push(ProbeResult {
                    id: probe.id.clone(),
                    outcome,
                });
            }
            answered.extend(probes);
        }
        Err(failed(name, t!("targets.error.rounds")))
    }

    fn run_probes<'p>(
        &self,
        chain: &Chain<'_>,
        probes: &'p [Probe],
        lenient: bool,
    ) -> Result<Vec<(&'p Probe, Outcome)>, Failure> {
        let (effects, reads): (Vec<_>, Vec<_>) = probes.iter().partition(|probe| probe.effect);
        let mut results = Vec::new();
        // Without a way to the place of a probe the plugin learns that it could not be run.
        let prepare = |probe| match self.runnable(chain, probe) {
            Ok(ready) => Ok(Ok(ready)),
            Err(failure @ Failure::Failed { .. }) if lenient => Ok(Err(Outcome::Failed {
                message: failure.to_string(),
            })),
            Err(failure) => Err(failure),
        };
        // Probes that change something run one after another, and what was read before is old.
        for probe in effects {
            let outcome = match prepare(probe)? {
                Ok(ready) => self.host.run(vec![ready]).pop().ok_or(Failure::Stopped)?,
                Err(outcome) => outcome,
            };
            self.cached(BTreeMap::clear);
            results.push((probe, outcome));
        }
        let mut missing = Vec::new();
        for probe in reads {
            let key = cache_key(chain, probe);
            match self.cached(|cache| cache.get(&key).cloned()) {
                Some(outcome) => results.push((probe, outcome)),
                None => match prepare(probe)? {
                    Ok(ready) => missing.push((probe, key, ready)),
                    Err(outcome) => results.push((probe, outcome)),
                },
            }
        }
        let (asked, commands): (Vec<_>, Vec<_>) = missing
            .into_iter()
            .map(|(probe, key, runnable)| ((probe, key), runnable))
            .unzip();
        let outcomes = if commands.is_empty() {
            Vec::new()
        } else {
            self.host.run(commands)
        };
        if self.host.cancelled() {
            return Err(Failure::Stopped);
        }
        for ((probe, key), outcome) in asked.into_iter().zip(outcomes) {
            self.cached(|cache| cache.insert(key, outcome.clone()));
            results.push((probe, outcome));
        }
        Ok(results)
    }

    fn cached<T>(&self, action: impl FnOnce(&mut BTreeMap<String, Outcome>) -> T) -> T {
        action(&mut self.cache.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn runnable(&self, chain: &Chain<'_>, probe: &Probe) -> Result<(Runnable, Duration), Failure> {
        let longest = if probe.effect {
            LONGEST_EFFECT
        } else {
            LONGEST
        };
        let timeout = Duration::from_millis(probe.timeout_ms).clamp(SHORTEST, longest);
        let ready = self.local(chain, &probe.command)?;
        let runnable = Runnable {
            program: ready.program,
            stops: ready.stops,
        };
        Ok((runnable, timeout))
    }

    /// The command for this computer that runs a program in the first target of the chain.
    fn wrap(
        &self,
        chain: &Chain<'_>,
        invocation: &Invocation,
        show: bool,
    ) -> Result<Ready, Failure> {
        let run = token().map_err(|error| failed(&chain[0].saved.name, error))?;
        let launch = self.launch(chain, invocation, &run)?;
        let mut ready = self.local(chain, &launch.command)?;
        let mut stops = Stops::default();
        // What would stop a stop command itself is not needed: it has a deadline.
        for stop in &launch.stop {
            stops.before.push(Stop {
                program: self.local(chain, stop)?.program,
                repaired: !launch.cleanup.is_empty(),
            });
        }
        for cleanup in &launch.cleanup {
            stops.after.push(self.local(chain, cleanup)?.program);
        }
        stops.before.append(&mut ready.stops.before);
        stops.after.append(&mut ready.stops.after);
        ready.stops = stops;
        let mut exits = launch.exits;
        ready.exits.retain(|exit| {
            let hides = |known: &Exit| known.code == exit.code && known.stderr.is_empty();
            !exits.iter().any(hides)
        });
        exits.append(&mut ready.exits);
        ready.exits = exits;
        ready.display = if show && chain.len() > 1 {
            // The other target shows what this one shows, not what this one runs.
            self.shown(&chain[1..], launch.display)?
        } else {
            launch.display
        };
        Ok(ready)
    }

    fn launch(
        &self,
        chain: &Chain<'_>,
        invocation: &Invocation,
        run: &str,
    ) -> Result<Launch, Failure> {
        let name = &chain[0].saved.name;
        let reply = self.ask(chain, Rules::strict(self.effects), |plugin, target| {
            let request = CommandRequest {
                target,
                run: run.to_owned(),
                program: invocation.program.clone(),
                args: invocation.args.clone(),
                directory: invocation.directory.clone(),
                variables: invocation.variables.clone(),
                paths: chain[0].saved.paths.clone(),
                preview: !self.effects,
            };
            Ok(match self.host.command(plugin, &request)? {
                CommandReply::Probes { probes } => Answer::Probes(probes),
                CommandReply::Launch(launch) => Answer::Done(Ok(launch)),
                CommandReply::Failed { message } => Answer::Done(Err(message)),
            })
        })?;
        reply.map_err(|message| failed(name, message))
    }

    /// What the rest of the chain shows for a program that it wraps.
    fn shown(&self, chain: &Chain<'_>, display: Vec<String>) -> Result<Vec<String>, Failure> {
        let mut words = display.into_iter();
        let inner = Invocation {
            program: words.next().unwrap_or_default(),
            args: words.collect(),
            directory: Directory::Any,
            variables: BTreeMap::new(),
        };
        let run = token().map_err(|error| failed(&chain[0].saved.name, error))?;
        let launch = self.launch(chain, &inner, &run)?;
        if chain.len() == 1 {
            return Ok(launch.display);
        }
        self.shown(&chain[1..], launch.display)
    }

    /// A command of the first target of the chain, made one for this computer.
    fn local(&self, chain: &Chain<'_>, command: &Command) -> Result<Ready, Failure> {
        let target = chain[0];
        if chain.len() > 1 {
            if !command.input.is_empty() {
                // The other target may use the input of its client itself.
                let message = t!("targets.error.input_through", through = chain[1].saved.name);
                return Err(failed(&target.saved.name, message));
            }
            let mut variables = BTreeMap::new();
            for (name, value) in &command.variables {
                let Value::Text(text) = value else {
                    // It would be readable among the arguments of the other target's client.
                    let message = t!(
                        "targets.error.secret_through",
                        through = chain[1].saved.name
                    );
                    return Err(failed(&target.saved.name, message));
                };
                variables.insert(name.clone(), text.clone());
            }
            let invocation = Invocation {
                program: command.program.clone(),
                args: command.args.clone(),
                directory: match &command.directory {
                    Some(directory) => Directory::Absolute(directory.clone()),
                    None => Directory::Any,
                },
                variables,
            };
            return self.wrap(&chain[1..], &invocation, false);
        }
        let mut local = workspace::tool(&command.program);
        local.args(&command.args);
        local.current_dir(
            command
                .directory
                .as_deref()
                .map_or(self.root, |directory| Path::new(directory)),
        );
        for (name, value) in &command.variables {
            match value {
                Value::Text(text) => local.env(name, text),
                Value::Secret(field) => {
                    let secret = self.host.secret(&target.saved.id, field);
                    let secret = secret.map_err(|error| {
                        let message = t!("targets.error.secret", field = field, error = error);
                        failed(&target.saved.name, message)
                    })?;
                    local.env(name, secret)
                }
            };
        }
        Ok(Ready {
            program: Program {
                command: local,
                input: command.input.clone(),
                utf16: command.utf16,
            },
            display: Vec::new(),
            stops: Stops::default(),
            exits: Vec::new(),
        })
    }

    /// Checks every step on the way to a target, the closest to this computer first, and reports
    /// each with its place on the way: 0 is the target itself.
    pub(crate) fn check(&self, id: &str, asked: bool, report: &mut dyn FnMut(usize, StepState)) {
        let (chain, broken) = self.way(id);
        if let Some((step, failure)) = broken {
            report(step, StepState::Failed(failure));
            for skipped in 0..step {
                report(skipped, StepState::Skipped);
            }
            return;
        }
        for step in (0..chain.len()).rev() {
            report(step, StepState::Checking);
            match self.check_step(&chain[step..], asked) {
                Ok(detail) => report(step, StepState::Ok(detail)),
                Err(failure) => {
                    report(step, StepState::Failed(failure));
                    for skipped in 0..step {
                        report(skipped, StepState::Skipped);
                    }
                    return;
                }
            }
        }
    }

    fn check_step(&self, chain: &Chain<'_>, asked: bool) -> Result<String, Failure> {
        // A check that the person asked for may start what a run would start.
        self.ask(chain, Rules::strict(asked), |plugin, target| {
            let request = CheckRequest { target, asked };
            Ok(match self.host.check(plugin, &request)? {
                Check::Probes { probes } => Answer::Probes(probes),
                Check::Ok { detail } => Answer::Done(Ok(detail)),
                Check::Failed { message, offer } => Answer::Done(Err(Failure::Failed {
                    name: chain[0].saved.name.clone(),
                    message,
                    offer,
                    refused: true,
                })),
            })
        })?
    }

    /// The settings of a target, and why it cannot be used when the way to it is broken: then the
    /// form is there to repair it, without what probes would tell. `show` gets the form as soon as
    /// the plugin describes it, while the probes for its choices run. Only an action may change
    /// anything.
    pub(crate) fn form(
        &self,
        id: &str,
        changed: Option<&str>,
        action: Option<&str>,
        show: &mut dyn FnMut(&Form),
    ) -> Result<(Form, Option<Failure>), Failure> {
        let find = |target: &&Target| target.saved.id == id;
        let target = self.targets.iter().find(find);
        let target = target.ok_or_else(|| failed("", t!("targets.error.missing")))?;
        self.kind(target)?;
        let request = |target| FormRequest {
            target,
            changed: changed.map(str::to_owned),
            action: action.map(str::to_owned),
        };
        let (chain, broken) = self.way(id);
        if let Some((_, failure)) = broken {
            let asked = request(Self::request(target, Place::default()));
            let form = self.host.form(&target.saved.plugin, &asked);
            let mut form = form.map_err(|error| self.plugin_failure(target, &error))?;
            form.probes.clear();
            return Ok((form, Some(failure)));
        }
        let rules = Rules {
            effects: action.is_some(),
            lenient: true,
        };
        let form = self.ask(&chain, rules, |plugin, target| {
            let mut form = self.host.form(plugin, &request(target))?;
            let probes = std::mem::take(&mut form.probes);
            if probes.is_empty() {
                return Ok(Answer::Done(form));
            }
            show(&form);
            Ok(Answer::Probes(probes))
        })?;
        Ok((form, None))
    }

    fn request(target: &Target, place: Place) -> Request {
        Request {
            kind: target.saved.kind.clone(),
            settings: target.settings(),
            secrets: target.local.secrets.clone(),
            place,
            results: Vec::new(),
            locale: rust_i18n::locale().to_string(),
        }
    }
}

fn failed(name: &str, message: impl Into<String>) -> Failure {
    Failure::Failed {
        name: name.to_owned(),
        message: message.into(),
        offer: None,
        refused: false,
    }
}

/// A result holds for a command, for the target, and for the settings of all it runs through.
fn cache_key(chain: &Chain<'_>, probe: &Probe) -> String {
    let through: Vec<_> = chain[1..]
        .iter()
        .map(|target| (&target.saved, &target.local))
        .collect();
    serde_json::json!([chain[0].saved.id, probe.id, probe.command, through]).to_string()
}

/// Marks the process of one run.
fn token() -> Result<String, String> {
    let mut bytes = [0; 12];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests;
