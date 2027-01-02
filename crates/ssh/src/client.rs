//! The command `ssh` with the settings of a target, and what it knows about the host.

use crate::askpass;
use neruvik_plugin_sdk::targets::{Command, Probe, Target};

/// The settings.
pub const HOST: &str = "host";
pub const PORT: &str = "port";
pub const USER: &str = "user";
pub const LOGIN: &str = "login";
pub const KEY: &str = "key";
pub const PASSWORD: &str = "password";

/// The values of [`LOGIN`].
pub const AGENT: &str = "agent";

/// The first version that asks a helper even when there is a terminal.
const ASKS_HELPER: (u32, u32) = (8, 4);

/// The keys that `ssh` tries when the settings name none.
const DEFAULT_KEYS: [&str; 7] = [
    "~/.ssh/id_rsa",
    "~/.ssh/id_ecdsa",
    "~/.ssh/id_ecdsa_sk",
    "~/.ssh/id_ed25519",
    "~/.ssh/id_ed25519_sk",
    "~/.ssh/id_xmss",
    "~/.ssh/id_dsa",
];

/// How a target logs in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Login {
    /// With what the settings of SSH and its agent have.
    Agent,
    Key,
    Password,
}

/// How the target logs in.
#[must_use]
pub fn login(target: &Target) -> Login {
    match target.setting(LOGIN) {
        KEY => Login::Key,
        PASSWORD => Login::Password,
        _ => Login::Agent,
    }
}

/// What a connection is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    /// Finds out whether the target can be used. Its log is read by the plugin.
    Check,
    /// Runs a program of the project.
    Run,
    /// Ends a program, for which there is little time.
    Stop,
}

/// Why a host, a port or a user cannot be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wrong {
    /// It could be read as an option.
    Option,
    /// It has a character that no name has. Some versions of `ssh` hand names to a shell.
    Character,
    /// A host with a user or a port, which have fields of their own.
    MoreThanHost,
    Port,
    /// A path where `ssh` would replace a part.
    Pattern,
}

fn has_wrong_character(text: &str) -> bool {
    text.chars().any(|letter| {
        letter.is_whitespace() || letter.is_control() || "'`\"$\\;&<>|(){}*?!#".contains(letter)
    })
}

/// Why the value of a field cannot be used. An empty one has no fault here.
#[must_use]
pub fn wrong(field: &str, value: &str) -> Option<Wrong> {
    let named = matches!(field, HOST | USER | PORT);
    if named && value.starts_with('-') {
        return Some(Wrong::Option);
    }
    match field {
        PORT if !value.is_empty() => {
            let port = value.parse::<u16>().ok().filter(|port| *port > 0);
            let digits = value.bytes().all(|byte| byte.is_ascii_digit());
            (port.is_none() || !digits).then_some(Wrong::Port)
        }
        // One colon is before a port, and several are in an address of IPv6.
        HOST if value.contains(['@', '/']) || value.matches(':').count() == 1 => {
            Some(Wrong::MoreThanHost)
        }
        // A user can have a domain of Windows.
        USER if has_wrong_character(&value.replace('\\', "")) || value.ends_with('\\') => {
            Some(Wrong::Character)
        }
        HOST if has_wrong_character(value) => Some(Wrong::Character),
        KEY if value.contains('%') || value.contains("${") => Some(Wrong::Pattern),
        KEY if value.contains(char::is_control) => Some(Wrong::Character),
        _ => None,
    }
}

/// The path of the key. `ssh-keygen` does not know what `~` is.
#[must_use]
pub fn key(target: &Target) -> String {
    let path = target.setting(KEY);
    match (path.strip_prefix("~/"), &target.place.home) {
        (Some(rest), Some(home)) => format!("{}/{rest}", home.trim_end_matches(['/', '\\'])),
        _ => path.to_owned(),
    }
}

/// `ssh` with everything up to the host.
///
/// The person's own settings are read too, but these options come first: a connection of this
/// plugin never asks, never accepts a key of a host by itself, uses no connection that something
/// else has opened, and leaves none open.
fn options(purpose: Purpose, checking: &str) -> Command {
    let (level, seconds) = match purpose {
        // The key of the host is only in the log for debugging. `-v` would also reach the `ssh`
        // for a host on the way.
        Purpose::Check => ("DEBUG1", "10"),
        Purpose::Run => ("INFO", "10"),
        Purpose::Stop => ("INFO", "4"),
    };
    let mut command = Command::new("ssh").arg("-T");
    for option in [
        &format!("LogLevel={level}"),
        &format!("ConnectTimeout={seconds}"),
        &format!("StrictHostKeyChecking={checking}"),
        "UpdateHostKeys=no",
        "FingerprintHash=sha256",
        "ServerAliveInterval=10",
        "ServerAliveCountMax=3",
        "ControlMaster=no",
        "ControlPath=none",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
        "RemoteCommand=none",
    ] {
        command = command.args(["-o", option]);
    }
    if purpose == Purpose::Check {
        // Not for programs: many systems send this one to the host.
        command = command.variable("LC_ALL", "C");
    }
    command
}

/// Adds the port, the user and the host. What is empty is left to the person's own settings.
fn to_host(mut command: Command, target: &Target) -> Command {
    for (option, field) in [("-p", PORT), ("-l", USER)] {
        let value = target.setting(field);
        if !value.is_empty() {
            command = command.args([option, value]);
        }
    }
    command.args(["--", target.setting(HOST)])
}

fn helped(command: Command, helper: &str) -> Command {
    command
        .variable("SSH_ASKPASS", helper)
        .variable("SSH_ASKPASS_REQUIRE", "force")
        .variable(askpass::ASKED, "1")
}

/// The options for the way to log in.
fn logged_in(mut command: Command, target: &Target) -> Command {
    let options: &[&str] = match login(target) {
        Login::Agent => &["BatchMode=yes"],
        Login::Key => &["BatchMode=yes", "IdentitiesOnly=yes"],
        Login::Password => &[
            "BatchMode=no",
            "NumberOfPasswordPrompts=1",
            "PubkeyAuthentication=no",
            "PreferredAuthentications=password,keyboard-interactive",
        ],
    };
    for option in options {
        command = command.args(["-o", option]);
    }
    if login(target) == Login::Key {
        command = command.args(["-i", &key(target)]);
    }
    command
}

/// The command that logs in and runs a text there. `helper` is the program that answers `ssh`.
#[must_use]
pub fn connect(
    target: &Target,
    host: &Host,
    purpose: Purpose,
    helper: &str,
    remote: String,
) -> Command {
    let command = logged_in(options(purpose, "yes"), target);
    let mut command = helped(command, helper);
    if login(target) == Login::Password {
        command = command
            .secret(askpass::PASSWORD, PASSWORD)
            .variable(askpass::LOGIN, host.logins());
    }
    to_host(command, target).arg(remote)
}

/// The command that adds the key of the host to the known ones, if it has this fingerprint. `ssh`
/// compares it with the key that it gets, and then ends without a login.
#[must_use]
pub fn trust(target: &Target, helper: &str, fingerprint: &str) -> Command {
    let command = options(Purpose::Check, "ask").args([
        "-o",
        "BatchMode=no",
        "-o",
        "PreferredAuthentications=none",
    ]);
    let command = helped(command, helper).variable(askpass::FINGERPRINT, fingerprint);
    to_host(command, target).arg("true")
}

/// The words that the editor shows for a program that runs there.
#[must_use]
pub fn shown(target: &Target, remote: String) -> Vec<String> {
    let mut words = vec!["ssh".to_owned()];
    let mut option = |name: &str, value: String| {
        if !value.is_empty() {
            words.extend([name.to_owned(), value]);
        }
    };
    if login(target) == Login::Key {
        option("-i", target.setting(KEY).to_owned());
    }
    option("-p", target.setting(PORT).to_owned());
    let host = target.setting(HOST);
    words.push(match target.setting(USER) {
        "" => host.to_owned(),
        user => format!("{user}@{host}"),
    });
    words.push(remote);
    words
}

/// The probe that asks for the version, and whether there is an `ssh` at all.
#[must_use]
pub fn version_probe() -> Probe {
    Probe::new("version", Command::new("ssh").arg("-V"))
}

/// Whether a version of `ssh` is too old to take answers from a helper. One that cannot be read is
/// not.
#[must_use]
pub fn is_old(version: &str) -> bool {
    let number = |text: &str| -> Option<(u32, u32)> {
        let start = text.find(|letter: char| letter.is_ascii_digit())?;
        let (major, rest) = text[start..].split_once('.')?;
        let end = rest
            .find(|letter: char| !letter.is_ascii_digit())
            .unwrap_or(rest.len());
        Some((major.parse().ok()?, rest[..end].parse().ok()?))
    };
    version
        .split_whitespace()
        .find(|word| word.starts_with("OpenSSH_"))
        .and_then(number)
        .is_some_and(|version| version < ASKS_HELPER)
}

/// The probe that asks `ssh` what it makes of the settings. It connects to nothing.
#[must_use]
pub fn host_probe(target: &Target) -> Probe {
    let command = logged_in(options(Purpose::Run, "yes"), target).arg("-G");
    Probe::new("host", to_host(command, target))
}

/// The host as `ssh` knows it, with the person's own settings.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Host {
    /// The name or address that it connects to.
    pub name: String,
    pub port: String,
    pub user: String,
    /// The hosts on the way, as the settings name them. Empty without any.
    pub jump: String,
    /// The keys that the settings name. Empty when they leave it to `ssh`.
    pub keys: Vec<String>,
    /// The name that the key of the host is kept with.
    alias: String,
    /// The first file with known keys.
    known_hosts: String,
    /// The variables that it sends to the host, as patterns.
    sent: Vec<String>,
}

impl Host {
    /// Reads the output of [`host_probe`].
    #[must_use]
    pub fn read(output: &str) -> Self {
        let mut host = Self::default();
        for line in output.lines() {
            let Some((key, value)) = line.trim_end().split_once(' ') else {
                continue;
            };
            match key {
                "hostname" => host.name = value.into(),
                "port" => host.port = value.into(),
                "user" => host.user = value.into(),
                "proxyjump" if value != "none" => host.jump = value.into(),
                "identityfile" if value != "none" => host.keys.push(value.into()),
                "hostkeyalias" if value != "none" => host.alias = value.into(),
                "userknownhostsfile" => {
                    let file = value.split(' ').next().unwrap_or_default();
                    host.known_hosts = file.into();
                }
                "sendenv" => host.sent.extend(value.split(' ').map(str::to_owned)),
                _ => {}
            }
        }
        // Without any in the settings `ssh` lists all that it tries.
        let own = |key: &String| !DEFAULT_KEYS.contains(&key.as_str());
        if host.keys.len() > 1 && !host.keys.iter().any(own) {
            host.keys.clear();
        }
        host
    }

    /// Who a password is for, as `ssh` names them in its questions.
    fn logins(&self) -> String {
        let mut logins = format!("{}@{}", self.user, self.name);
        if !self.alias.is_empty() {
            logins.push_str(&format!("\n{}@{}", self.user, self.alias));
        }
        logins
    }

    /// Whether the person's own settings send the variable with the password to the host. An
    /// option cannot take that back.
    #[must_use]
    pub fn gets_password(&self) -> bool {
        self.sent
            .iter()
            .any(|pattern| matches(pattern.as_bytes(), askpass::PASSWORD.as_bytes()))
    }

    /// The probe that looks for a key of the host among the known ones.
    #[must_use]
    pub fn known_probe(&self) -> Option<Probe> {
        if self.known_hosts.is_empty() || self.known_hosts == "none" || self.name.is_empty() {
            return None;
        }
        let name = match (self.alias.as_str(), self.port.as_str()) {
            ("", "22" | "") => self.name.clone(),
            ("", port) => format!("[{}]:{port}", self.name),
            (alias, _) => alias.to_owned(),
        };
        let find = ["-F", &name, "-f", &self.known_hosts];
        Some(Probe::new("known", Command::new("ssh-keygen").args(find)))
    }
}

/// Whether a pattern with `*` and `?` has the name, such as one of `SendEnv`.
pub(crate) fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.split_first(), name.split_first()) {
        (None, None) => true,
        (Some((b'*', rest)), _) => {
            matches(rest, name) || !name.is_empty() && matches(pattern, &name[1..])
        }
        (Some((b'?', pattern)), Some((_, name))) => matches(pattern, name),
        (Some((letter, pattern)), Some((own, name))) if letter == own => matches(pattern, name),
        _ => false,
    }
}

/// The probe that tells what is wrong with a key that the host refused. An empty passphrase opens
/// one that has none.
#[must_use]
pub fn key_probe(target: &Target) -> Probe {
    let command = Command::new("ssh-keygen").args(["-y", "-P", "", "-f", &key(target)]);
    Probe::new("key", command.variable("LC_ALL", "C"))
}

/// What is wrong with the file of a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyFault {
    Missing,
    /// It has a passphrase, and no agent has the key.
    Passphrase,
    /// Others can read it, so `ssh` does not use it.
    Open,
    Broken,
}

/// Reads the errors of [`key_probe`] when it failed.
#[must_use]
pub fn key_fault(errors: &str) -> KeyFault {
    if errors.contains("incorrect passphrase") {
        KeyFault::Passphrase
    } else if errors.contains("bad permissions") || errors.contains("are too open") {
        KeyFault::Open
    } else if errors.contains("No such file") {
        KeyFault::Missing
    } else {
        KeyFault::Broken
    }
}

#[cfg(test)]
mod tests;
