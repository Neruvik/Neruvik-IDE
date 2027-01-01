//! The plugin `neruvik.ssh`: programs on another computer that has the project already.

use crate::client::{
    self, AGENT, HOST, Host, KEY, KeyFault, LOGIN, Login, PASSWORD, PORT, Purpose, USER, Wrong,
};
use crate::errors::{self, Trouble};
use crate::hosts::{self, Entry};
use crate::{hostkey, remote};
use neruvik_plugin_sdk::fields::{self, Field};
use neruvik_plugin_sdk::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Directory, Exit, Form, FormRequest,
    Kind, Launch, Offer, Os, Outcome, PathPair, Place, PlaceReply, PlaceRequest, Probe, Provider,
    Store, Summary, Target,
};
use neruvik_plugin_sdk::{Panel, ui};
use neruvik_posix_target::{paths, process};
use rust_i18n::t;
use std::path::Path;

/// The ID of the plugin.
pub const ID: &str = "neruvik.ssh";
/// The kind of its targets.
pub const KIND: &str = "ssh";
/// The setting with the directory of the project on the host.
pub const DIRECTORY: &str = "directory";
/// The button that shows the fingerprint of the host key.
pub const FINGERPRINT: &str = "fingerprint";

const READY: &str = "ready";
const TRUST: &str = "trust";
/// Longer than `ssh` waits for a host, so that it can say why there is no answer.
const PATIENCE_MS: u64 = 25_000;

/// The provider of the plugin.
#[derive(Debug)]
pub struct Ssh {
    /// The program that answers `ssh`, which is the plugin itself.
    helper: String,
}

/// Why a target cannot be used yet.
enum Unready {
    Probes(Vec<Probe>),
    Failed {
        message: String,
        offer: Option<Offer>,
    },
}

impl Unready {
    fn failed(message: impl Into<String>) -> Self {
        Self::Failed {
            message: message.into(),
            offer: None,
        }
    }
}

fn text(key: &str, target: &Target) -> String {
    t!(key, locale = &target.locale).into_owned()
}

/// Why the value of a field cannot be used. Checked before every command, because the settings can
/// come from a project that someone else made, and can be saved before the form answers.
fn problem(target: &Target, field: &str) -> Option<String> {
    let value = target.setting(field);
    let key = match (field, client::wrong(field, value)) {
        (_, Some(Wrong::Option)) => "ssh.error.option",
        (_, Some(Wrong::Character)) => "ssh.error.character",
        (_, Some(Wrong::MoreThanHost)) => "ssh.error.more_than_host",
        (_, Some(Wrong::Port)) => "ssh.error.port",
        (_, Some(Wrong::Pattern)) => "ssh.error.pattern",
        (HOST, None) if value.is_empty() => "ssh.error.no_host",
        (KEY, None) if value.is_empty() => "ssh.error.no_key",
        (PASSWORD, None) if !target.secrets.contains(PASSWORD) => "ssh.error.no_password",
        (DIRECTORY, None) if !value.is_empty() && !value.starts_with('/') => "ssh.error.directory",
        _ => return None,
    };
    Some(text(key, target))
}

fn first_problem(target: &Target) -> Option<String> {
    let login = match client::login(target) {
        Login::Agent => None,
        Login::Key => Some(KEY),
        Login::Password => Some(PASSWORD),
    };
    [HOST, PORT, USER, DIRECTORY]
        .into_iter()
        .chain(login)
        .find_map(|field| problem(target, field))
}

/// The field with why its value cannot be used. One that is still empty is not marked.
fn marked(field: Field, target: &Target) -> Field {
    let id = field.id().to_owned();
    match problem(target, &id).filter(|_| !target.setting(&id).is_empty()) {
        Some(error) => field.error(error),
        None => field,
    }
}

/// The host as `ssh` knows it, once it was asked.
fn known_host(target: &Target) -> Option<Host> {
    let output = target.result("host")?.output()?;
    Some(Host::read(output))
}

/// Asks `ssh` for its version and for the host. Neither connects to anything.
fn prepared(target: &Target) -> Result<Host, Unready> {
    if let Some(error) = first_problem(target) {
        return Err(Unready::failed(error));
    }
    let probes = [client::version_probe(), client::host_probe(target)];
    let missing: Vec<Probe> = probes
        .into_iter()
        .filter(|probe| target.result(&probe.id).is_none())
        .collect();
    let (Some(version), Some(outcome), true) = (
        target.result("version"),
        target.result("host"),
        missing.is_empty(),
    ) else {
        return Err(Unready::Probes(missing));
    };
    if [version, outcome].contains(&&Outcome::NotFound) {
        return Err(Unready::failed(text("ssh.error.missing", target)));
    }
    let Some(host) = known_host(target) else {
        return Err(Unready::failed(silent(outcome, target)));
    };
    if client::login(target) == Login::Password {
        if is_old(target) {
            return Err(Unready::failed(text("ssh.error.old", target)));
        }
        if host.gets_password() {
            return Err(Unready::failed(text("ssh.error.send_env", target)));
        }
    }
    Ok(host)
}

fn is_old(target: &Target) -> bool {
    match target.result("version") {
        Some(Outcome::Exited { stderr, .. }) => client::is_old(stderr),
        _ => false,
    }
}

/// The reason that a command gave for its failure.
fn silent(outcome: &Outcome, target: &Target) -> String {
    let reason = match outcome {
        Outcome::Exited { stderr, .. } => errors::reason(stderr),
        Outcome::Failed { message } => message.clone(),
        _ => String::new(),
    };
    if reason.is_empty() {
        return text("ssh.error.silent", target);
    }
    t!("ssh.error.other", locale = &target.locale, reason = reason).into_owned()
}

/// What the person sees for a trouble. The name that `ssh` connects to is replaced with the one
/// in the settings; that of a host on the way stays.
fn told(trouble: Trouble, host: &Host, target: &Target) -> Unready {
    let locale = &target.locale;
    let own = target.setting(HOST);
    let named = |name: String| if name == host.name { own.into() } else { name };
    let message = match trouble {
        Trouble::Name { host } => t!("ssh.error.name", locale = locale, host = named(host)),
        Trouble::Closed { host, port } => t!(
            "ssh.error.closed",
            locale = locale,
            host = named(host),
            port = port
        ),
        Trouble::Silent { host } => {
            let name = host.map_or_else(|| own.to_owned(), named);
            t!("ssh.error.silent_host", locale = locale, host = name)
        }
        Trouble::UnknownKey { fingerprint } => {
            let old = is_old(target);
            let key = if old {
                "ssh.error.unknown_key_old"
            } else {
                "ssh.error.unknown_key"
            };
            let message = t!(key, locale = locale, host = own, fingerprint = fingerprint);
            let offer = Offer {
                action: hostkey::trust_action(&fingerprint),
                label: text("ssh.trust", target),
            };
            return Unready::Failed {
                message: message.into_owned(),
                offer: (!old).then_some(offer),
            };
        }
        Trouble::ChangedKey { fingerprint, known } => {
            let known = known.unwrap_or_else(|| "known_hosts".into());
            t!(
                "ssh.error.changed_key",
                locale = locale,
                host = own,
                fingerprint = fingerprint,
                known = known
            )
        }
        Trouble::RevokedKey => t!("ssh.error.revoked_key", locale = locale, host = own),
        Trouble::OnTheWay { reason } => {
            t!("ssh.error.on_the_way", locale = locale, reason = reason)
        }
        Trouble::Refused { methods } => return refused(&methods, host, target),
        Trouble::Other { reason } if !reason.is_empty() => {
            t!("ssh.error.other", locale = locale, reason = reason)
        }
        Trouble::Other { .. } => t!("ssh.error.silent", locale = locale),
    };
    Unready::failed(message)
}

/// Why the host refused the login, as far as it can be known here.
fn refused(methods: &[String], host: &Host, target: &Target) -> Unready {
    let locale = &target.locale;
    let (name, user) = (target.setting(HOST), host.user.as_str());
    let path = target.setting(KEY);
    let takes = |method: &str| methods.is_empty() || methods.iter().any(|known| known == method);
    let key = match client::login(target) {
        Login::Agent => "ssh.error.refused_agent",
        Login::Password if !takes("password") && !takes("keyboard-interactive") => {
            "ssh.error.no_passwords"
        }
        Login::Password => "ssh.error.refused_password",
        Login::Key => {
            let Some(outcome) = target.result("key") else {
                return Unready::Probes(vec![client::key_probe(target)]);
            };
            match outcome {
                Outcome::Exited {
                    code: Some(code),
                    stderr,
                    ..
                } if *code != 0 => match client::key_fault(stderr) {
                    KeyFault::Missing => "ssh.error.key_missing",
                    KeyFault::Passphrase => "ssh.error.key_passphrase",
                    KeyFault::Open => "ssh.error.key_open",
                    KeyFault::Broken => "ssh.error.key_broken",
                },
                _ => "ssh.error.refused_key",
            }
        }
    };
    let message = t!(key, locale = locale, host = name, user = user, path = path);
    Unready::failed(message)
}

/// Where a program starts on the host. Empty for a command that does not depend on it.
fn directory(request: &CommandRequest) -> Result<String, String> {
    let target = &request.target;
    let found = paths::directory(
        &request.directory,
        target.setting(DIRECTORY),
        &request.paths,
    );
    match found {
        Ok(path) if path.is_empty() && request.directory != Directory::Any => {
            Err(text("ssh.error.no_directory", target))
        }
        Ok(path) => Ok(path),
        Err(path) => {
            Err(t!("ssh.error.unmapped", locale = &target.locale, path = path).into_owned())
        }
    }
}

/// What the exit codes mean that are not only those of the program.
fn exits(request: &CommandRequest, host: &Host) -> Vec<Exit> {
    let target = &request.target;
    let (locale, name) = (&target.locale, target.setting(HOST));
    let program = &request.program[..request.program.floor_char_boundary(200)];
    let exit = |code, message: String, stderr: String| Exit {
        code,
        message,
        stderr,
        client: false,
    };
    let there = |key: &str| t!(key, locale = locale, program = program, host = name).into_owned();
    let mut exits = vec![
        exit(126, there("ssh.exit.not_run"), String::new()),
        exit(127, there("ssh.exit.not_found"), String::new()),
    ];
    // Both have the exit code of `ssh`, which a program can have too: PHP ends with it after a
    // fatal error. So the message of `ssh` has to be there.
    for (key, texts) in [
        (
            "ssh.exit.never_connected",
            errors::never_connected(&host.user, &host.name),
        ),
        ("ssh.exit.lost", errors::lost(&host.name)),
    ] {
        let message = there(key);
        exits.extend(
            texts
                .into_iter()
                .filter(|text| text.len() <= 256)
                .map(|text| exit(errors::FAILED, message.clone(), text)),
        );
    }
    exits
}

impl Ssh {
    /// The plugin, whose program at this path answers the questions of `ssh`.
    #[must_use]
    pub fn new(helper: impl Into<String>) -> Self {
        Self {
            helper: helper.into(),
        }
    }

    fn connect(&self, target: &Target, host: &Host, purpose: Purpose, remote: String) -> Command {
        client::connect(target, host, purpose, &self.helper, remote)
    }

    /// The probe that logs in and looks for what a run needs.
    fn ready_probe(&self, target: &Target, host: &Host, directory: &str) -> Probe {
        let remote = remote::ready(directory);
        Probe {
            timeout_ms: PATIENCE_MS,
            ..Probe::new(READY, self.connect(target, host, Purpose::Check, remote))
        }
    }

    /// Whether a program can run in the directory of the host, or the probes that tell it.
    fn verify(&self, target: &Target, directory: &str) -> Result<String, Unready> {
        let host = prepared(target)?;
        let Some(outcome) = target.result(READY) else {
            let probe = self.ready_probe(target, &host, directory);
            return Err(Unready::Probes(vec![probe]));
        };
        let locale = &target.locale;
        let name = target.setting(HOST);
        let (code, stdout, stderr) = match outcome {
            Outcome::Exited {
                code: Some(errors::FAILED),
                stderr,
                ..
            } => return Err(told(errors::read(stderr), &host, target)),
            Outcome::TimedOut => {
                return Err(told(Trouble::Silent { host: None }, &host, target));
            }
            Outcome::Exited {
                code: Some(code),
                stdout,
                stderr,
            } => (*code, stdout, stderr),
            _ => return Err(Unready::failed(silent(outcome, target))),
        };
        if !remote::is_here(stdout) {
            // A shell that only transfers files, or a system without `sh`.
            let reason = Some(errors::reason(stderr))
                .filter(|reason| !reason.is_empty())
                .unwrap_or_else(|| stdout.lines().next().unwrap_or_default().trim().to_owned());
            let reason = reason[..reason.floor_char_boundary(300)].to_owned();
            let message = t!(
                "ssh.error.shell",
                locale = locale,
                host = name,
                reason = reason
            );
            return Err(Unready::failed(message));
        }
        let message = match code {
            0 => {
                let ready = t!("ssh.ready", locale = locale, user = host.user, host = name);
                return Ok(ready.into_owned());
            }
            process::NO_DIRECTORY => t!(
                "ssh.error.missing_directory",
                locale = locale,
                host = name,
                directory = directory
            ),
            process::NO_PROC => t!("ssh.error.no_proc", locale = locale, host = name),
            _ => return Err(Unready::failed(silent(outcome, target))),
        };
        Err(Unready::failed(message))
    }

    fn launch(&self, request: &CommandRequest, host: &Host, directory: &str) -> Launch {
        let target = &request.target;
        let (run, program) = (&request.run, (&*request.program, &*request.args));
        let input = remote::input(run, &request.variables);
        let started = remote::run(run, directory, program, !input.is_empty());
        let end = |words: &[String]| {
            let remote = remote::own(words);
            vec![self.connect(target, host, Purpose::Stop, remote)]
        };
        let shown = remote::shown(
            directory,
            &request.program,
            &request.args,
            &request.variables,
        );
        Launch {
            command: self
                .connect(target, host, Purpose::Run, started)
                .input(input),
            display: client::shown(target, shown),
            stop: end(&process::stop(run)),
            cleanup: end(&process::cleanup(run)),
            exits: exits(request, host),
        }
    }

    /// The row with the key of the host: what is known without asking the host, and more after a
    /// click.
    fn key_row(&self, request: &FormRequest, probes: &mut Vec<Probe>) -> Field {
        let target = &request.target;
        let locale = &target.locale;
        let row = fields::button(
            FINGERPRINT,
            text("ssh.host_key", target),
            text("ssh.fingerprint", target),
        );
        let still = |row: Field| row.description(text("ssh.host_key.note", target));
        let host = match prepared(target) {
            Ok(host) => host,
            Err(Unready::Probes(missing)) => {
                probes.extend(missing);
                return still(row);
            }
            Err(Unready::Failed { message, .. }) => {
                return match request.action {
                    Some(_) => row.error(message),
                    None => still(row),
                };
            }
        };
        let action = request.action.as_deref();
        if let Some(fingerprint) = action.and_then(hostkey::trusted) {
            return self.trusted(row, target, &fingerprint, probes);
        }
        if action == Some(FINGERPRINT) {
            let Some(outcome) = target.result(READY) else {
                let directory = target.setting(DIRECTORY);
                probes.push(self.ready_probe(target, &host, directory));
                return still(row);
            };
            return shown_key(row, outcome, &host, target);
        }
        let Some(probe) = host.known_probe() else {
            return still(row);
        };
        match target.result(&probe.id) {
            None => {
                probes.push(probe);
                still(row)
            }
            Some(found) if found.output().is_some() => {
                row.description(t!("ssh.host_key.known", locale = locale))
            }
            Some(_) => still(row),
        }
    }

    /// Adds the key that the person confirmed to the known ones, and tells whether it is there.
    fn trusted(
        &self,
        row: Field,
        target: &Target,
        fingerprint: &str,
        probes: &mut Vec<Probe>,
    ) -> Field {
        let locale = &target.locale;
        let Some(outcome) = target.result(TRUST) else {
            probes.push(Probe {
                timeout_ms: PATIENCE_MS,
                effect: true,
                ..Probe::new(TRUST, client::trust(target, &self.helper, fingerprint))
            });
            return row.description(text("ssh.host_key.note", target));
        };
        let stored =
            matches!(outcome, Outcome::Exited { stderr, .. } if hostkey::is_stored(stderr));
        if stored {
            let note = t!(
                "ssh.host_key.shown",
                locale = locale,
                fingerprint = fingerprint
            );
            return row.description(note);
        }
        let sent = match outcome {
            Outcome::Exited { stderr, .. } => hostkey::sent(stderr),
            _ => None,
        };
        if sent.is_some_and(|sent| sent != fingerprint) {
            return row.error(text("ssh.error.other_key", target));
        }
        row.error(silent(outcome, target))
    }
}

/// The row after a click on its button.
fn shown_key(row: Field, outcome: &Outcome, host: &Host, target: &Target) -> Field {
    let locale = &target.locale;
    let log = match outcome {
        Outcome::Exited { stderr, .. } => stderr.as_str(),
        _ => "",
    };
    let trouble = match outcome {
        Outcome::Exited {
            code: Some(errors::FAILED),
            ..
        } => Some(errors::read(log)),
        Outcome::Exited { .. } => None,
        _ => Some(Trouble::Silent { host: None }),
    };
    let Some(fingerprint) = hostkey::sent(log) else {
        let told = trouble.map(|trouble| told(trouble, host, target));
        return match told {
            Some(Unready::Failed { message, .. }) => row.error(message),
            _ => row.error(silent(outcome, target)),
        };
    };
    let (key, wrong) = match trouble {
        Some(Trouble::UnknownKey { .. }) => ("ssh.host_key.unknown", false),
        Some(Trouble::ChangedKey { .. }) => ("ssh.host_key.changed", true),
        Some(Trouble::RevokedKey) => ("ssh.host_key.revoked", true),
        _ => ("ssh.host_key.shown", false),
    };
    let note = t!(key, locale = locale, fingerprint = fingerprint);
    if wrong {
        row.error(note)
    } else {
        row.description(note)
    }
}

impl Provider for Ssh {
    fn kinds(&self, locale: &str) -> Vec<Kind> {
        vec![Kind {
            id: KIND.into(),
            name: "SSH".into(),
            description: t!("ssh.description", locale = locale).into_owned(),
            badge: "S".into(),
            ..Kind::default()
        }]
    }

    fn form(&self, request: &FormRequest) -> Result<Form, String> {
        let mut probes = Vec::new();
        let target = &request.target;
        let host_key = self.key_row(request, &mut probes);
        let directory = target.setting(DIRECTORY);
        let usable = !directory.is_empty() && problem(target, DIRECTORY).is_none();
        let pair = usable.then(|| PathPair {
            project: ".".into(),
            target: directory.into(),
            origin: text("ssh.paths.directory", target),
        });
        // The address and the way to log in are the person's own.
        let own = [HOST, PORT, USER, LOGIN, KEY];
        Ok(Form {
            view: Some(view(target, host_key)),
            stores: own.map(|field| (field.into(), Store::Computer)).into(),
            summary: Summary {
                title: text("ssh.summary", target),
                variant: String::new(),
                step: target.setting(HOST).chars().take(60).collect(),
            },
            paths: pair.into_iter().collect(),
            probes,
        })
    }

    fn check(&self, request: &CheckRequest) -> Check {
        let target = &request.target;
        match self.verify(target, target.setting(DIRECTORY)) {
            Ok(detail) => Check::Ok { detail },
            Err(Unready::Probes(probes)) => Check::Probes { probes },
            Err(Unready::Failed { message, offer }) => Check::Failed { message, offer },
        }
    }

    fn place(&self, request: &PlaceRequest) -> PlaceReply {
        let target = &request.target;
        if let Some(message) = problem(target, DIRECTORY) {
            return PlaceReply::Failed { message };
        }
        PlaceReply::Known(Place {
            root: paths::root(target.setting(DIRECTORY), &request.paths),
            os: Some(Os::Linux),
            at: Some(text("ssh.at", target)),
            ..Place::default()
        })
    }

    fn command(&self, request: &CommandRequest) -> CommandReply {
        let target = &request.target;
        let ready = directory(request)
            .map_err(Unready::failed)
            .and_then(|directory| {
                let host = prepared(target)?;
                // What the editor shows needs no connection.
                if !request.preview {
                    self.verify(target, &directory)?;
                }
                Ok(self.launch(request, &host, &directory))
            });
        match ready {
            Ok(launch) => CommandReply::Launch(launch),
            Err(Unready::Probes(probes)) => CommandReply::Probes { probes },
            Err(Unready::Failed { message, .. }) => CommandReply::Failed { message },
        }
    }
}

/// The host, to choose from those in the person's own settings of SSH or to type. One from there
/// says where it leads.
fn host_field(listed: &[Entry], chosen: Option<&Entry>, known: &Host, target: &Target) -> Field {
    let label = text("ssh.host", target);
    if listed.is_empty() {
        return fields::text(HOST, label)
            .description(text("ssh.host.note", target))
            .hint("build.example.com");
    }
    let note = match chosen {
        None => t!(
            "ssh.host.choose",
            locale = &target.locale,
            file = hosts::FILE
        ),
        Some(entry) => {
            // Until `ssh` has said it, the file has to do.
            let address = [&known.name, &entry.address, &entry.name]
                .into_iter()
                .find(|address| !address.is_empty());
            let key = if known.jump.is_empty() {
                "ssh.host.from"
            } else {
                "ssh.host.from_through"
            };
            t!(
                key,
                locale = &target.locale,
                file = hosts::FILE,
                address = address.map_or("", String::as_str),
                jump = known.jump
            )
        }
    };
    let options = listed.iter().map(|entry| {
        let label = if entry.address.is_empty() || entry.address == entry.name {
            String::new()
        } else {
            format!("{} · {}", entry.name, entry.address)
        };
        (entry.name.clone(), label)
    });
    fields::select(HOST, label)
        .description(note)
        .options(options)
        .editable()
}

/// The keys that the settings name for a login that uses them.
fn key_note(known: &Host, target: &Target) -> Option<String> {
    if known.keys.is_empty() || client::login(target) != Login::Agent {
        return None;
    }
    let note = t!(
        "ssh.login.from",
        locale = &target.locale,
        file = hosts::FILE,
        keys = known.keys.join(", ")
    );
    Some(note.into_owned())
}

fn view(target: &Target, host_key: Field) -> ui::View {
    let known = known_host(target).unwrap_or_default();
    let listed = match &target.place.home {
        Some(home) => hosts::read(Path::new(home)),
        None => Vec::new(),
    };
    let chosen = listed
        .iter()
        .find(|entry| entry.name == target.setting(HOST));
    let login_note = chosen.and_then(|_| key_note(&known, target));
    let host = host_field(&listed, chosen, &known, target);
    let port = if known.port.is_empty() {
        "22".into()
    } else {
        known.port
    };
    // What is left empty comes from the person's own settings of SSH.
    let access = [
        fields::text(PORT, text("ssh.port", target)).hint(port),
        fields::text(USER, text("ssh.user", target)).hint(known.user),
    ];
    let logins = [
        (AGENT, text("ssh.login.agent", target)),
        (KEY, text("ssh.login.key", target)),
        (PASSWORD, text("ssh.login.password", target)),
    ];
    let mut panel = Panel::new(KIND, 1)
        .field(marked(host.refresh(), target))
        .row(
            "access",
            text("ssh.access", target),
            access.map(|field| marked(field.refresh(), target)),
        )
        .field(
            fields::choice(LOGIN, text("ssh.login", target), logins)
                .description(login_note.unwrap_or_default())
                .refresh(),
        );
    match client::login(target) {
        Login::Agent => {}
        Login::Key => {
            let key = fields::file(KEY, text("ssh.key", target))
                .description(text("ssh.key.note", target))
                .hint("~/.ssh/id_ed25519");
            panel = panel.field(marked(key.refresh(), target));
        }
        Login::Password => {
            let password = fields::secret(PASSWORD, text("ssh.password", target))
                .description(text("ssh.password.note", target));
            panel = panel.field(password.refresh());
        }
    }
    let directory = fields::text(DIRECTORY, text("ssh.directory", target))
        .description(text("ssh.directory.note", target))
        .hint("/srv/app");
    panel
        .field(host_key)
        .field(marked(directory.refresh(), target))
        .build()
}

#[cfg(test)]
mod tests;
