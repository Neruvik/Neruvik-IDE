//! The plugin `neruvik.wsl`: programs in a distribution of this computer.
//!
//! Opening a target only lists the distributions: a stopped one starts with a run, or with a check
//! that the person asked for.

use crate::distributions::{self, Distributions, Unlisted};
use crate::launch::{self, Session};
use crate::paths::{Location, Refused, There};
use neruvik_plugin_sdk::fields::{self, Field};
use neruvik_plugin_sdk::targets::{
    Check, CheckRequest, CommandReply, CommandRequest, Directory, Exit, Form, FormRequest, Kind,
    Launch, Os, Outcome, PathPair, Place, PlaceReply, PlaceRequest, Probe, Provider, Store,
    Summary, Target,
};
use neruvik_plugin_sdk::{Panel, ui};
use neruvik_posix_target::{paths, process};
use rust_i18n::t;

/// The ID of the plugin.
pub const ID: &str = "neruvik.wsl";
/// The kind of its targets.
pub const KIND: &str = "wsl";
/// The setting with the name of the distribution; empty for the default one.
pub const DISTRIBUTION: &str = "distribution";
/// The setting with the user; empty for the default one of the distribution.
pub const USER: &str = "user";
/// The switch for the environment of the login shell. It is on unless it is `false`.
pub const LOGIN: &str = "login";

/// The probes that look into the distribution: one that runs, and one that has to be started.
const READY: &str = "ready";
const START: &str = "start";
/// Asks a running distribution where it has the project.
const ROOT: &str = "root";
/// Longer than WSL waits for a distribution to start.
const STARTING_MS: u64 = 90_000;
/// The exit code of `wsl.exe` when it fails itself. No program in Linux can end with it.
const CLIENT_FAILED: i32 = -1;

/// The provider of the plugin.
#[derive(Clone, Copy, Debug)]
pub struct Wsl;

/// Why a target cannot be used yet.
enum Unready {
    Probes(Vec<Probe>),
    Failed(String),
}

fn text(key: &str, target: &Target) -> String {
    t!(key, locale = &target.locale).into_owned()
}

/// Why the value of a field cannot be used. Checked before every command, because the settings can
/// come from a project that someone else made.
fn problem(target: &Target, field: &str) -> Option<String> {
    let value = target.setting(field);
    let key = if value.starts_with('-') {
        "wsl.error.option"
    } else if value.chars().any(char::is_control) {
        "wsl.error.character"
    } else {
        return None;
    };
    Some(text(key, target))
}

fn on_windows(target: &Target) -> bool {
    target.place.os == Some(Os::Windows)
}

fn login(target: &Target) -> bool {
    target.setting(LOGIN) != "false"
}

/// The list of distributions, once the probes for it have run.
fn listed(target: &Target) -> Result<Result<Distributions, Unlisted>, Vec<Probe>> {
    let [names, default, running] = [
        distributions::NAMES,
        distributions::DEFAULT,
        distributions::RUNNING,
    ]
    .map(|probe| target.result(probe));
    match (names, default, running) {
        (Some(names), Some(default), Some(running)) => {
            Ok(Distributions::read(names, default, running))
        }
        _ => Err(distributions::probes()
            .into_iter()
            .filter(|probe| target.result(&probe.id).is_none())
            .collect()),
    }
}

fn unlisted(why: &Unlisted, target: &Target) -> String {
    match why {
        Unlisted::NoClient => text("wsl.error.no_client", target),
        Unlisted::Silent => text("wsl.error.silent", target),
        Unlisted::Failed(reason) => t!(
            "wsl.error.unlisted",
            locale = &target.locale,
            reason = reason
        )
        .into_owned(),
    }
}

/// The distribution of the settings, as `wsl.exe` writes its name.
fn chosen(target: &Target, found: &Distributions) -> Result<String, String> {
    let wanted = target.setting(DISTRIBUTION);
    if found.names.is_empty() {
        return Err(text("wsl.error.no_distribution", target));
    }
    if wanted.is_empty() {
        let default = found.default.clone();
        return default.ok_or_else(|| text("wsl.error.no_default", target));
    }
    let known = found.find(wanted).map(str::to_owned);
    known.ok_or_else(|| gone(wanted, target))
}

fn gone(name: &str, target: &Target) -> String {
    t!("wsl.error.gone", locale = &target.locale, name = name).into_owned()
}

/// The settings and the list, before anything looks into the distribution.
fn prepared(target: &Target) -> Result<(Distributions, Session), Unready> {
    if !on_windows(target) {
        return Err(Unready::Failed(text("wsl.unavailable", target)));
    }
    let wrong = [DISTRIBUTION, USER]
        .into_iter()
        .find_map(|field| problem(target, field));
    if let Some(error) = wrong {
        return Err(Unready::Failed(error));
    }
    let found = match listed(target) {
        Ok(Ok(found)) => found,
        Ok(Err(why)) => return Err(Unready::Failed(unlisted(&why, target))),
        Err(probes) => return Err(Unready::Probes(probes)),
    };
    let distribution = chosen(target, &found).map_err(Unready::Failed)?;
    let session = Session {
        distribution,
        user: target.setting(USER).to_owned(),
        login: login(target),
    };
    Ok((found, session))
}

fn refused(why: &Refused, path: &str, distribution: &str, target: &Target) -> String {
    let locale = &target.locale;
    match why {
        Refused::Network => t!("wsl.error.network", locale = locale, path = path),
        Refused::Distribution(other) => t!(
            "wsl.error.other_distribution",
            locale = locale,
            path = path,
            other = other,
            name = distribution
        ),
        Refused::Relative => t!("wsl.error.path", locale = locale, path = path),
    }
    .into_owned()
}

/// Where a program starts in the distribution.
///
/// The directory of the project of this computer is translated every time: a pair of paths that
/// the plugin found can come with the project from another computer, so only one that the person
/// wrote counts before it.
fn directory(request: &CommandRequest, distribution: &str) -> Result<Option<There>, String> {
    let target = &request.target;
    let relative = match &request.directory {
        Directory::Any => return Ok(None),
        Directory::Absolute(path) => return Ok(Some(There::Linux(path.clone()))),
        Directory::Project(relative) => paths::plain(relative),
    };
    if let Some(mapped) = paths::map(&by_hand(&request.paths), relative) {
        return Ok(Some(There::Linux(mapped)));
    }
    let Some(root) = target.place.root.as_deref() else {
        let message = t!(
            "wsl.error.unmapped",
            locale = &target.locale,
            path = relative
        );
        return Err(message.into_owned());
    };
    Location::read(root)
        .and_then(|root| root.join(relative).there(distribution))
        .map(Some)
        .map_err(|why| refused(&why, root, distribution, target))
}

/// The pairs that the person wrote.
fn by_hand(pairs: &[PathPair]) -> Vec<PathPair> {
    let own = pairs.iter().filter(|pair| pair.origin.is_empty());
    own.cloned().collect()
}

/// The directory as the person reads it.
fn written(directory: Option<&There>) -> String {
    match directory {
        Some(There::Linux(path) | There::Windows(path)) => path.clone(),
        None => String::new(),
    }
}

/// What the script of [`Session::ready`], or `wsl.exe` before it, answered.
fn answered(
    outcome: &Outcome,
    session: &Session,
    directory: Option<&There>,
    target: &Target,
) -> Result<String, String> {
    let locale = &target.locale;
    let (name, user) = (&session.distribution, &session.user);
    let code = match outcome {
        Outcome::Exited { code, stdout, .. } => {
            if let Some(user) = launch::ready_user(stdout).filter(|_| *code == Some(0)) {
                let ready = t!("wsl.ready", locale = locale, user = user, name = name);
                return Ok(ready.into_owned());
            }
            *code
        }
        Outcome::TimedOut => {
            return Err(t!("wsl.error.not_started", locale = locale, name = name).into_owned());
        }
        Outcome::NotFound => return Err(text("wsl.error.no_client", target)),
        Outcome::Failed { .. } => None,
    };
    let said = distributions::reason(outcome);
    let message = if distributions::is_gone(&said) {
        return Err(gone(name, target));
    } else if distributions::is_unknown_user(&said) {
        t!("wsl.error.user", locale = locale, user = user, name = name)
    } else if code == Some(launch::NO_DIRECTORY) {
        let directory = written(directory);
        t!(
            "wsl.error.no_directory",
            locale = locale,
            directory = directory,
            name = name
        )
    } else if code == Some(launch::NO_PROC) {
        t!("wsl.error.no_proc", locale = locale, name = name)
    } else if said.is_empty() {
        t!("wsl.error.failed", locale = locale, name = name)
    } else {
        t!(
            "wsl.error.other",
            locale = locale,
            name = name,
            reason = said
        )
    };
    Err(message.into_owned())
}

/// Whether a program can run there, or the probes that tell it. `may_start` allows a stopped
/// distribution to start; without it the answer only says that it is stopped.
fn verify(
    target: &Target,
    found: &Distributions,
    session: &Session,
    directory: Option<&There>,
    may_start: bool,
) -> Result<String, Unready> {
    let locale = &target.locale;
    let answer = |outcome| answered(outcome, session, directory, target).map_err(Unready::Failed);
    if let Some(outcome) = target.result(START) {
        let ready = answer(outcome)?;
        return Ok(format!("{ready} {}", text("wsl.started", target)));
    }
    if let Some(outcome) = target.result(READY) {
        return answer(outcome);
    }
    let running = found.is_running(&session.distribution);
    if !running && !may_start {
        let name = &session.distribution;
        return Ok(t!("wsl.stopped", locale = locale, name = name).into_owned());
    }
    let silent = text("wsl.error.shell", target);
    let command = session.ready(directory, &silent);
    let probe = if running {
        Probe {
            timeout_ms: 30_000,
            ..Probe::new(READY, command)
        }
    } else {
        Probe {
            timeout_ms: STARTING_MS,
            effect: true,
            ..Probe::new(START, command)
        }
    };
    Err(Unready::Probes(vec![probe]))
}

fn exits(request: &CommandRequest, session: &Session) -> Vec<Exit> {
    let target = &request.target;
    let (locale, name) = (&target.locale, &session.distribution);
    let program = &request.program[..request.program.floor_char_boundary(200)];
    let exit = |code, key: &str| Exit {
        code,
        message: t!(key, locale = locale, program = program, name = name).into_owned(),
        stderr: String::new(),
        client: code == CLIENT_FAILED,
    };
    vec![
        exit(CLIENT_FAILED, "wsl.exit.client"),
        exit(126, "wsl.exit.not_run"),
        exit(127, "wsl.exit.not_found"),
    ]
}

fn launched(request: &CommandRequest, session: &Session, directory: Option<&There>) -> Launch {
    let target = &request.target;
    let (run, program) = (&request.run, (&*request.program, &*request.args));
    let silent = text("wsl.error.shell", target);
    let shown = directory.map(|directory| match directory {
        There::Linux(path) => path.clone(),
        There::Windows(path) => {
            Location::read(path).map_or_else(|_| path.clone(), |path| path.guess())
        }
    });
    Launch {
        command: session.program(run, directory, program, &request.variables, &silent),
        display: session.shown(shown.as_deref(), program, &request.variables),
        stop: vec![session.end(process::stop(run))],
        cleanup: vec![session.end(process::cleanup(run))],
        exits: exits(request, session),
    }
}

/// Where a distribution that runs has a path of Windows, or the probe that tells it. None when it
/// does not have it.
fn mounted(
    target: &Target,
    distribution: &str,
    windows: String,
) -> Result<Option<String>, Box<Probe>> {
    let Some(outcome) = target.result(ROOT) else {
        let args = ["--distribution", distribution, "--exec", "wslpath", "-u"];
        let args = args.into_iter().map(str::to_owned).chain([windows]);
        return Err(Box::new(Probe::new(ROOT, distributions::client(args))));
    };
    let said = outcome.output().map(str::trim);
    let said = said.filter(|said| said.starts_with('/'));
    Ok(said.map(str::to_owned))
}

/// Where a run has the directory of the project, for a target that runs through this one. A
/// stopped distribution is started only when the person asked for something that needs it.
fn root(request: &PlaceRequest) -> Result<Option<String>, Unready> {
    let target = &request.target;
    let (found, session) = prepared(target)?;
    if let Some(mapped) = paths::map(&by_hand(&request.paths), ".") {
        return Ok(Some(mapped));
    }
    let Some(root) = target.place.root.as_deref() else {
        return Ok(None);
    };
    let name = &session.distribution;
    let refused = |why| Unready::Failed(refused(&why, root, name, target));
    let location = Location::read(root).map_err(refused)?;
    let windows = match location.there(name).map_err(refused)? {
        There::Linux(path) => return Ok(Some(path)),
        There::Windows(windows) => windows,
    };
    if !found.is_running(name) {
        if !request.asked {
            return Ok(Some(location.guess()));
        }
        verify(target, &found, &session, None, true)?;
    }
    match mounted(target, name, windows) {
        Ok(there) => Ok(Some(there.unwrap_or_else(|| location.guess()))),
        Err(probe) => Err(Unready::Probes(vec![*probe])),
    }
}

/// Where the distribution has the directory of the project, for the list of paths. A running one
/// is asked, because it can mount the drives elsewhere; nothing starts for this.
fn pair(
    target: &Target,
    found: &Distributions,
    distribution: &str,
    probes: &mut Vec<Probe>,
) -> Result<Option<PathPair>, String> {
    let Some(root) = target.place.root.as_deref() else {
        return Ok(None);
    };
    let location = Location::read(root)
        .and_then(|location| location.there(distribution).map(|there| (location, there)));
    let (location, there) = location.map_err(|why| refused(&why, root, distribution, target))?;
    let mut path = location.guess();
    if let There::Windows(windows) = there
        && found.is_running(distribution)
    {
        match mounted(target, distribution, windows) {
            Ok(there) => path = there.unwrap_or(path),
            Err(probe) => probes.push(*probe),
        }
    }
    Ok(Some(PathPair {
        project: ".".into(),
        target: path,
        origin: text("wsl.paths.automatic", target),
    }))
}

/// The row with the distribution, and the pairs of paths that go with it.
fn distribution_row(target: &Target, probes: &mut Vec<Probe>, pairs: &mut Vec<PathPair>) -> Field {
    let locale = &target.locale;
    let row = fields::select(DISTRIBUTION, text("wsl.distribution", target))
        .description(text("wsl.distribution.note", target))
        .refresh();
    let row = match problem(target, DISTRIBUTION) {
        Some(error) => row.error(error),
        None => row,
    };
    let wanted = target.setting(DISTRIBUTION);
    let default = text("wsl.distribution.default", target);
    let only_saved = |row: Field| {
        let saved = (!wanted.is_empty()).then(|| (wanted.to_owned(), String::new()));
        row.options([(String::new(), default.clone())].into_iter().chain(saved))
    };
    // Elsewhere there is nothing to ask, and the settings are only shown.
    if !on_windows(target) {
        return only_saved(row);
    }
    let found = match listed(target) {
        Ok(Ok(found)) => found,
        Ok(Err(why)) => return only_saved(row).failed(unlisted(&why, target)),
        Err(missing) => {
            probes.extend(missing);
            return only_saved(row).loading();
        }
    };
    let named = found.default.as_ref().map_or_else(
        || default.clone(),
        |name| t!("wsl.distribution.default_is", locale = locale, name = name).into_owned(),
    );
    let mut options = vec![(String::new(), named)];
    options.extend(found.offered().map(|name| (name.to_owned(), String::new())));
    // One that was set by hand, also written in another way.
    if !wanted.is_empty() && !options.iter().any(|(value, _)| value == wanted) {
        options.push((wanted.to_owned(), String::new()));
    }
    let mut row = row.options(options);
    let distribution = match chosen(target, &found) {
        Ok(distribution) => distribution,
        Err(error) => return row.error(error),
    };
    if !found.is_running(&distribution) {
        row = row.description(text("wsl.distribution.stopped", target));
    }
    match pair(target, &found, &distribution, probes) {
        Ok(pair) => pairs.extend(pair),
        Err(error) => row = row.error(error),
    }
    row
}

fn view(target: &Target, distribution: Field) -> ui::View {
    let user = fields::text(USER, text("wsl.user", target))
        .hint(text("wsl.user.default", target))
        .refresh();
    let user = match problem(target, USER) {
        Some(error) => user.error(error),
        None => user,
    };
    let login = fields::switch(LOGIN, text("wsl.login", target), true)
        .description(text("wsl.login.note", target))
        .refresh();
    Panel::new(KIND, 1)
        .field(distribution)
        .field(user)
        .field(login)
        .build()
}

impl Provider for Wsl {
    fn kinds(&self, locale: &str) -> Vec<Kind> {
        let os = if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        };
        self.kinds_on(locale, Some(os))
    }

    fn kinds_on(&self, locale: &str, os: Option<Os>) -> Vec<Kind> {
        let here = os.map_or(cfg!(windows), |os| os == Os::Windows);
        let unavailable = (!here).then(|| t!("wsl.unavailable", locale = locale).into_owned());
        vec![Kind {
            id: KIND.into(),
            name: "WSL".into(),
            description: t!("wsl.description", locale = locale).into_owned(),
            badge: "W".into(),
            unavailable,
            ..Kind::default()
        }]
    }

    fn form(&self, request: &FormRequest) -> Result<Form, String> {
        let target = &request.target;
        let (mut probes, mut pairs) = (Vec::new(), Vec::new());
        let distribution = distribution_row(target, &mut probes, &mut pairs);
        Ok(Form {
            view: Some(view(target, distribution)),
            // The user is the person's own; the distribution is what the project needs.
            stores: [(USER.to_owned(), Store::Computer)].into(),
            summary: Summary {
                title: text("wsl.summary", target),
                variant: String::new(),
                step: "WSL".into(),
            },
            paths: pairs,
            probes,
        })
    }

    fn check(&self, request: &CheckRequest) -> Check {
        let target = &request.target;
        let checked = prepared(target).and_then(|(found, session)| {
            let root = target.place.root.as_deref();
            let root = root.map(|root| {
                Location::read(root)
                    .and_then(|location| location.there(&session.distribution))
                    .map_err(|why| {
                        Unready::Failed(refused(&why, root, &session.distribution, target))
                    })
            });
            let root = root.transpose()?;
            verify(target, &found, &session, root.as_ref(), request.asked)
        });
        match checked {
            Ok(detail) => Check::Ok { detail },
            Err(Unready::Probes(probes)) => Check::Probes { probes },
            Err(Unready::Failed(message)) => Check::Failed {
                message,
                offer: None,
            },
        }
    }

    fn place(&self, request: &PlaceRequest) -> PlaceReply {
        match root(request) {
            Ok(root) => PlaceReply::Known(Place {
                root,
                os: Some(Os::Linux),
                at: Some(text("wsl.at", &request.target)),
                ..Place::default()
            }),
            Err(Unready::Probes(probes)) => PlaceReply::Probes { probes },
            Err(Unready::Failed(message)) => PlaceReply::Failed { message },
        }
    }

    fn command(&self, request: &CommandRequest) -> CommandReply {
        let target = &request.target;
        let ready = prepared(target).and_then(|(found, session)| {
            let directory = directory(request, &session.distribution).map_err(Unready::Failed)?;
            // What the editor shows starts nothing.
            if !request.preview {
                verify(target, &found, &session, directory.as_ref(), true)?;
            }
            Ok(launched(request, &session, directory.as_ref()))
        });
        match ready {
            Ok(launch) => CommandReply::Launch(launch),
            Err(Unready::Probes(probes)) => CommandReply::Probes { probes },
            Err(Unready::Failed(message)) => CommandReply::Failed { message },
        }
    }
}

#[cfg(test)]
mod tests;
