//! Turns a program for a target into the command to run on this computer.
//!
//! A target can run through another one. Its plugin makes a command for the place of that other
//! target, whose plugin wraps it in turn, until the command is one for this computer. What a
//! plugin asks to run first, and the commands that stop a program, go the same way.

use super::process::{Program, Runnable, Stop, Stops, stop_limit};
use super::{Known, Proposed, Saved, Target, paths, plugins::Error as PluginError};
use crate::workspace;
use neruvik_plugin_api::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Directory, Exit, Form, FormRequest,
    Kind, Launch, Offer, Outcome, Place, PlaceReply, PlaceRequest, Probe, ProbeResult, Summary,
    Target as Request, Value,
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
/// How much longer a probe gets for each target that it goes through. The way there does not count
/// against the program at its end: `ssh` alone waits ten seconds for a host, and then logs in.
const LONGEST_STEP: Duration = Duration::from_secs(15);
/// Starting services can include downloading them.
const LONGEST_EFFECT: Duration = Duration::from_mins(5);

/// Asks plugins, runs commands and reads secrets for an [`Engine`].
pub(crate) trait Host {
    fn kinds(&self, plugin: &str) -> Result<Vec<Kind>, PluginError>;
    fn form(&self, plugin: &str, request: &FormRequest) -> Result<Form, PluginError>;
    fn check(&self, plugin: &str, request: &CheckRequest) -> Result<Check, PluginError>;
    fn place(&self, plugin: &str, request: &PlaceRequest) -> Result<PlaceReply, PluginError>;
    fn command(&self, plugin: &str, request: &CommandRequest) -> Result<CommandReply, PluginError>;
    /// Runs commands side by side, each with its deadline, and gives their outcomes in order.
    fn run(&self, commands: Vec<(Runnable, Duration)>) -> Vec<Outcome>;
    fn secret(&self, target: &Saved, field: &str) -> Result<String, String>;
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
    /// Something has to be started in the target with this name first, which only a run or the
    /// person does.
    Waiting(String),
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
            Self::Waiting(name) => write!(out, "{name}: {}", t!("targets.error.effect")),
            Self::Failed { name, message, .. } if name.is_empty() => out.write_str(message),
            Self::Failed { name, message, .. } => write!(out, "{name}: {message}"),
        }
    }
}

impl Failure {
    /// Whether another target on the way than the one with this name is at fault.
    fn is_farther(&self, name: &str) -> bool {
        match self {
            Self::Stopped => false,
            Self::Waiting(at_fault) | Self::Failed { name: at_fault, .. } => at_fault != name,
        }
    }
}

/// What an exit code means, with the name of the target that says it.
pub(crate) struct Explained {
    pub name: String,
    pub exit: Exit,
}

impl Explained {
    /// The exit code as a run of the target with this name tells it: what another one on the way
    /// says has that one's name.
    pub(crate) fn told(mut self, target: &str) -> Exit {
        if self.name != target {
            self.exit.message = format!("{}: {}", self.name, self.exit.message);
        }
        self.exit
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
    pub exits: Vec<Explained>,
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

/// A probe with the command for this computer, its deadline, and what exit codes say about the
/// targets that it goes through.
struct Prepared<'p> {
    probe: &'p Probe,
    runnable: Runnable,
    timeout: Duration,
    exits: Vec<Explained>,
}

/// What probes may do for a question.
#[derive(Clone, Copy)]
struct Rules {
    /// They may change something.
    effects: bool,
    /// One that its own target cannot run this way is a result for the plugin, not the end: a
    /// form is there to repair the settings.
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
    /// What targets are for those that run through them, by ID.
    places: RefCell<BTreeMap<String, Place>>,
    /// The values that the person has not accepted, by the ID of the target.
    proposed: RefCell<BTreeMap<String, Vec<Proposed>>>,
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
            places: RefCell::default(),
            proposed: RefCell::default(),
            started: Instant::now(),
        }
    }

    /// The command for this computer that runs a program in a target.
    pub(crate) fn prepare(&self, id: &str, invocation: &Invocation) -> Result<Ready, Failure> {
        let chain = self.chain(id)?;
        // Without effects it is only for the editor, and is never run.
        let preview = !self.effects;
        let (mut ready, launch) = self.wrap(&chain, invocation, preview)?;
        ready.display = self.shown(&chain[1..], launch)?;
        Ok(ready)
    }

    /// What a target is for the programs in it.
    pub(crate) fn place_in(&self, id: &str) -> Result<Place, Failure> {
        self.inside(&self.chain(id)?)
    }

    /// Runs commands in a target to their ends, side by side, and gives their outcomes in order.
    pub(crate) fn run_in(&self, id: &str, probes: &[Probe]) -> Result<Vec<Outcome>, Failure> {
        let chain = self.chain(id)?;
        let (mut commands, mut exits) = (Vec::new(), Vec::new());
        for probe in probes {
            let command = &probe.command;
            let variables = command
                .variables
                .iter()
                .filter_map(|(name, value)| match value {
                    Value::Text(text) => Some((name.clone(), text.clone())),
                    Value::Secret(_) => None,
                });
            let invocation = Invocation {
                program: command.program.clone(),
                args: command.args.clone(),
                directory: elsewhere(command.directory.clone()),
                variables: variables.collect(),
            };
            let (ready, _) = self.wrap(&chain, &invocation, false)?;
            let way = LONGEST_STEP * u32::try_from(chain.len()).unwrap_or(u32::MAX);
            let own = Duration::from_millis(probe.timeout_ms).clamp(SHORTEST, LONGEST);
            let runnable = Runnable {
                program: ready.program,
                stops: ready.stops,
            };
            commands.push((runnable, own + way));
            exits.push(ready.exits);
        }
        let outcomes = self.host.run(commands);
        if self.host.cancelled() {
            return Err(Failure::Stopped);
        }
        let outcomes = exits.iter().zip(outcomes);
        outcomes
            .map(|(exits, outcome)| lost(exits, outcome))
            .collect()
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

    /// Where the commands of the first target of the chain run. The target that it runs through
    /// says it: pairs of paths in the project's file can come from another computer, and only the
    /// plugin knows which of them it follows.
    fn place(&self, chain: &Chain<'_>) -> Result<Place, Failure> {
        if chain.len() > 1 {
            return self.inside(&chain[1..]);
        }
        let (os, root) = super::this_system();
        Ok(Place {
            root: root.or_else(|| Some(self.root.to_string_lossy().into_owned())),
            os: Some(os),
            home: super::this_home().map(|home| home.to_string_lossy().into_owned()),
            ..Place::default()
        })
    }

    /// What the first target of the chain is for programs in it.
    fn inside(&self, chain: &Chain<'_>) -> Result<Place, Failure> {
        let saved = &chain[0].saved;
        let known = self.places.borrow().get(&saved.id).cloned();
        if let Some(place) = known {
            return Ok(place);
        }
        let reply = self.ask(chain, Rules::strict(self.effects), |plugin, target| {
            let request = PlaceRequest {
                target,
                paths: saved.paths.clone(),
                asked: self.effects,
            };
            Ok(match self.host.place(plugin, &request)? {
                PlaceReply::Probes { probes } => Answer::Probes(probes),
                PlaceReply::Known(place) => Answer::Done(Ok(place)),
                PlaceReply::Failed { message } => Answer::Done(Err(message)),
            })
        })?;
        let place = Place {
            name: Some(saved.name.clone()),
            ..reply.map_err(|message| failed(&saved.name, message))?
        };
        let mut places = self.places.borrow_mut();
        places.insert(saved.id.clone(), place.clone());
        Ok(place)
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
        if !rules.lenient {
            self.accepted(target)?;
        }
        let mut request = self.request(target, self.place(chain)?)?;
        let mut answered: Vec<Probe> = Vec::new();
        for _ in 0..=MAX_ROUNDS {
            if self.host.cancelled() {
                return Err(Failure::Stopped);
            }
            let place = self.place(chain)?;
            if place != request.place {
                // Something was started on the way, and now more is known there.
                request.place = place;
                forget(&mut request, &mut answered);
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
                return Err(Failure::Waiting(name.clone()));
            }
            let results = self.run_probes(chain, &probes, rules.lenient)?;
            if probes.iter().any(|probe| probe.effect) {
                forget(&mut request, &mut answered);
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
        let name = &chain[0].saved.name;
        // The plugin learns that its probe cannot be run. A target farther on the way that is at
        // fault is not its affair.
        let prepare = |probe| match self.prepared(chain, probe) {
            Ok(ready) => Ok(Ok(ready)),
            Err(failure @ Failure::Failed { .. }) if lenient && !failure.is_farther(name) => {
                Ok(Err(Outcome::Failed {
                    message: failure.to_string(),
                }))
            }
            Err(failure) => Err(failure),
        };
        // Probes that change something run one after another, and what was read before is old.
        for probe in effects {
            let outcome = match prepare(probe)? {
                Ok(ready) => {
                    let ran = self.host.run(vec![(ready.runnable, ready.timeout)]).pop();
                    // It may have changed something also when the way to it was lost.
                    self.cached(BTreeMap::clear);
                    self.places.borrow_mut().clear();
                    lost(&ready.exits, ran.ok_or(Failure::Stopped)?)?
                }
                Err(outcome) => outcome,
            };
            results.push((probe, outcome));
        }
        let mut missing = Vec::new();
        for probe in reads {
            let key = cache_key(chain, probe);
            match self.cached(|cache| cache.get(&key).cloned()) {
                Some(outcome) => results.push((probe, outcome)),
                None => match prepare(probe)? {
                    Ok(ready) => missing.push((key, ready)),
                    Err(outcome) => results.push((probe, outcome)),
                },
            }
        }
        let (asked, commands): (Vec<_>, Vec<_>) = missing
            .into_iter()
            .map(|(key, ready)| {
                let command = (ready.runnable, ready.timeout);
                ((ready.probe, key, ready.exits), command)
            })
            .unzip();
        let outcomes = if commands.is_empty() {
            Vec::new()
        } else {
            self.host.run(commands)
        };
        if self.host.cancelled() {
            return Err(Failure::Stopped);
        }
        for ((probe, key, exits), outcome) in asked.into_iter().zip(outcomes) {
            let outcome = lost(&exits, outcome)?;
            self.cached(|cache| cache.insert(key, outcome.clone()));
            results.push((probe, outcome));
        }
        Ok(results)
    }

    fn cached<T>(&self, action: impl FnOnce(&mut BTreeMap<String, Outcome>) -> T) -> T {
        action(&mut self.cache.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn prepared<'p>(&self, chain: &Chain<'_>, probe: &'p Probe) -> Result<Prepared<'p>, Failure> {
        let longest = if probe.effect {
            LONGEST_EFFECT
        } else {
            LONGEST
        };
        let way = LONGEST_STEP * u32::try_from(chain.len() - 1).unwrap_or(u32::MAX);
        let own = Duration::from_millis(probe.timeout_ms).clamp(SHORTEST, longest);
        let left = MAX_TIME.saturating_sub(self.started.elapsed());
        let timeout = (own + way).min(left).max(SHORTEST);
        let ready = self.local(chain, &probe.command, false)?;
        Ok(Prepared {
            probe,
            runnable: Runnable {
                program: Program {
                    tail: probe.tail,
                    ..ready.program
                },
                stops: ready.stops,
            },
            timeout,
            exits: ready.exits,
        })
    }

    /// The command for this computer that runs a program in the first target of the chain, and
    /// what its plugin answered. With `preview` it is never run.
    fn wrap(
        &self,
        chain: &Chain<'_>,
        invocation: &Invocation,
        preview: bool,
    ) -> Result<(Ready, Launch), Failure> {
        let name = &chain[0].saved.name;
        let run = token().map_err(|error| failed(name, error))?;
        let mut launch = self.launch(chain, invocation, &run, preview)?;
        let mut ready = self.local(chain, &launch.command, preview)?;
        if !preview {
            // What would stop a stop command itself is not needed: it has a deadline.
            let end = |commands: &[Command]| -> Result<Vec<Program>, Failure> {
                let local = |command| Ok(self.local(chain, command, false)?.program);
                commands.iter().map(local).collect()
            };
            let stop = Stop {
                before: end(&launch.stop)?,
                after: end(&launch.cleanup)?,
                limit: stop_limit(chain.len() - 1),
            };
            ready.stops.0.insert(0, stop);
        }
        let exits = std::mem::take(&mut launch.exits);
        ready.exits.retain(|closer| {
            let code = closer.exit.code;
            let hides = |known: &Exit| known.code == code && known.stderr.is_empty();
            !exits.iter().any(hides)
        });
        let own = exits.into_iter().map(|exit| Explained {
            name: name.clone(),
            exit,
        });
        ready.exits.splice(..0, own);
        Ok((ready, launch))
    }

    fn launch(
        &self,
        chain: &Chain<'_>,
        invocation: &Invocation,
        run: &str,
        preview: bool,
    ) -> Result<Launch, Failure> {
        let name = &chain[0].saved.name;
        let rules = Rules::strict(self.effects && !preview);
        let reply = self.ask(chain, rules, |plugin, target| {
            let request = CommandRequest {
                target,
                run: run.to_owned(),
                program: invocation.program.clone(),
                args: invocation.args.clone(),
                directory: invocation.directory.clone(),
                variables: invocation.variables.clone(),
                paths: chain[0].saved.paths.clone(),
                preview,
                asked: self.effects,
            };
            Ok(match self.host.command(plugin, &request)? {
                CommandReply::Probes { probes } => Answer::Probes(probes),
                CommandReply::Launch(launch) => Answer::Done(Ok(launch)),
                CommandReply::Failed { message } => Answer::Done(Err(message)),
            })
        })?;
        reply.map_err(|message| failed(name, message))
    }

    /// What the editor shows for a program that these targets wrap: each shows what the one
    /// before it shows, not what that one runs.
    fn shown(&self, through: &Chain<'_>, launch: Launch) -> Result<Vec<String>, Failure> {
        let Some(next) = through.first() else {
            return Ok(launch.display);
        };
        let mut words = launch.display.into_iter();
        let inner = Invocation {
            program: words.next().unwrap_or_default(),
            args: words.collect(),
            directory: elsewhere(launch.command.directory),
            variables: BTreeMap::new(),
        };
        let run = token().map_err(|error| failed(&next.saved.name, error))?;
        let launch = self.launch(through, &inner, &run, true)?;
        self.shown(&through[1..], launch)
    }

    /// A command of the first target of the chain, made one for this computer. With `preview` it
    /// is never run.
    fn local(&self, chain: &Chain<'_>, command: &Command, preview: bool) -> Result<Ready, Failure> {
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
                directory: elsewhere(command.directory.clone()),
                variables,
            };
            let (ready, _) = self.wrap(&chain[1..], &invocation, preview)?;
            return Ok(ready);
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
                    let secret = self.host.secret(&target.saved, field);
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
                tail: false,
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
                    // It can also be a target closer to this computer that failed meanwhile.
                    let named = |target: &&Target| !failure.is_farther(&target.saved.name);
                    let at = chain[step..].iter().position(named).unwrap_or(0);
                    if at > 0 && matches!(failure, Failure::Waiting(_)) {
                        // Nothing is wrong, but nothing can be looked at either.
                        report(step, StepState::Skipped);
                    } else {
                        report(step + at, StepState::Failed(failure));
                    }
                    for skipped in 0..step + at {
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

    /// What a plugin says about a target without looking at anything, for a list.
    pub(crate) fn summary(&self, id: &str) -> Option<Summary> {
        let target = self.targets.iter().find(|target| target.saved.id == id)?;
        self.kind(target).ok()?;
        let request = FormRequest {
            target: self.request(target, Place::default()).ok()?,
            changed: None,
            action: None,
        };
        let form = self.host.form(&target.saved.plugin, &request).ok()?;
        Some(form.summary)
    }

    /// Where the project is in a target, see [`super::Launcher::paths`].
    pub(crate) fn paths(&self, id: &str) -> Known {
        let own = self.targets.iter().find(|target| target.saved.id == id);
        let own = own.map_or(&[][..], |target| &target.saved.paths);
        let pairs = match self.form(id, None, None, &mut |_| {}) {
            Ok((form, None)) => paths::settled(own, &form.paths),
            // Nobody could look.
            Ok((_, Some(_))) | Err(_) => paths::settled(own, own),
        };
        let root = self.chain(id).and_then(|chain| self.inside(&chain));
        Known {
            pairs,
            root: root.ok().and_then(|place| place.root),
        }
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
            return Ok((self.blind(target, request)?, Some(failure)));
        }
        let rules = Rules {
            effects: action.is_some(),
            lenient: true,
        };
        let mut described = None;
        let answer = self.ask(&chain, rules, |plugin, target| {
            let mut form = self.host.form(plugin, &request(target))?;
            let probes = std::mem::take(&mut form.probes);
            if probes.is_empty() {
                return Ok(Answer::Done(form));
            }
            show(&form);
            described = Some(form);
            Ok(Answer::Probes(probes))
        });
        match answer {
            Ok(form) => Ok((form, None)),
            Err(failure) if failure.is_farther(&target.saved.name) => {
                let form = described.map_or_else(|| self.blind(target, request), Ok)?;
                Ok((form, Some(failure)))
            }
            Err(failure) => Err(failure),
        }
    }

    /// The settings of a target whose place nobody can look at.
    fn blind(
        &self,
        target: &Target,
        request: impl FnOnce(Request) -> FormRequest,
    ) -> Result<Form, Failure> {
        let asked = request(self.request(target, Place::default())?);
        let form = self.host.form(&target.saved.plugin, &asked);
        let mut form = form.map_err(|error| self.plugin_failure(target, &error))?;
        form.probes.clear();
        Ok(form)
    }

    /// What a plugin hears about a target, without values that the person has not accepted.
    fn request(&self, target: &Target, place: Place) -> Result<Request, Failure> {
        let mut request = Self::whole(target, place);
        for proposed in self.proposed(target)? {
            request.settings.remove(&proposed.field);
        }
        Ok(request)
    }

    /// The same with every value, for a question that runs nothing.
    fn whole(target: &Target, place: Place) -> Request {
        Request {
            kind: target.saved.kind.clone(),
            settings: target.settings(),
            secrets: target.local.secrets.clone(),
            place,
            results: Vec::new(),
            locale: rust_i18n::locale().to_string(),
        }
    }

    /// The values of a target that the person has not accepted. Only its form tells which fields
    /// this computer keeps.
    fn proposed(&self, target: &Target) -> Result<Vec<Proposed>, Failure> {
        let id = &target.saved.id;
        if let Some(known) = self.proposed.borrow().get(id) {
            return Ok(known.clone());
        }
        let mut settings = target.saved.settings.keys();
        let proposed = if settings.all(|field| target.local.values.contains_key(field)) {
            Vec::new()
        } else {
            let request = FormRequest {
                target: Self::whole(target, Place::default()),
                changed: None,
                action: None,
            };
            let form = self.host.form(&target.saved.plugin, &request);
            target.proposed(&form.map_err(|error| self.plugin_failure(target, &error))?)
        };
        let mut known = self.proposed.borrow_mut();
        known.insert(id.clone(), proposed.clone());
        Ok(proposed)
    }

    /// Nothing is started, checked or connected while a value waits for the person.
    fn accepted(&self, target: &Target) -> Result<(), Failure> {
        let proposed = self.proposed(target)?;
        if proposed.is_empty() {
            return Ok(());
        }
        let labels: Vec<_> = proposed.iter().map(|it| it.label.as_str()).collect();
        let message = t!("targets.error.not_accepted", fields = labels.join(", "));
        Err(failed(&target.saved.name, message))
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

/// Where another target starts a command that has this directory.
fn elsewhere(directory: Option<String>) -> Directory {
    directory.map_or(Directory::Any, Directory::Absolute)
}

/// Drops what was read before something changed, so that it may be asked again.
fn forget(request: &mut Request, answered: &mut Vec<Probe>) {
    answered.retain(|probe| probe.effect);
    let kept = |result: &ProbeResult| answered.iter().any(|probe| probe.id == result.id);
    request.results.retain(kept);
}

/// The outcome of a probe, unless it only tells that a target on the way failed.
fn lost(exits: &[Explained], outcome: Outcome) -> Result<Outcome, Failure> {
    if let Outcome::Exited { code, stderr, .. } = &outcome {
        let mut exits = exits.iter();
        let found = exits.find(|known| known.exit.explains(*code, stderr));
        if let Some(Explained { name, exit }) = found
            && (exit.client || !exit.stderr.is_empty())
        {
            return Err(failed(name, exit.message.as_str()));
        }
    }
    Ok(outcome)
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
