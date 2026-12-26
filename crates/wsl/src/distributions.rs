//! The distributions that `wsl.exe` knows, and why it failed.
//!
//! `wsl.exe` writes its own texts in the language of Windows and, without `WSL_UTF8`, which only
//! newer versions know, in UTF-16LE. So only the names, the mark `*` and the error codes are read.

use neruvik_plugin_sdk::targets::{Command, Outcome, Probe};

/// The client. It is found on the `PATH`, where Windows has it.
pub const PROGRAM: &str = "wsl.exe";
/// Distributions that Docker Desktop keeps for itself. They are not offered.
const HIDDEN: &[&str] = &["docker-desktop", "docker-desktop-data"];

/// The IDs of the probes of [`probes`]: the names, the default one and the running ones.
pub const NAMES: &str = "names";
pub const DEFAULT: &str = "default";
pub const RUNNING: &str = "running";

/// A call of `wsl.exe` with these arguments.
#[must_use]
pub fn client<T: Into<String>>(args: impl IntoIterator<Item = T>) -> Command {
    let mut command = Command::new(PROGRAM).args(args).variable("WSL_UTF8", "1");
    command.utf16 = true;
    command
}

/// The probes that tell the distributions. None of them starts one.
#[must_use]
pub fn probes() -> [Probe; 3] {
    [
        Probe::new(NAMES, client(["--list", "--quiet"])),
        Probe::new(DEFAULT, client(["--list", "--verbose"])),
        Probe::new(RUNNING, client(["--list", "--running", "--quiet"])),
    ]
}

/// Whether two names are of one distribution: WSL does not tell their case apart.
#[must_use]
pub fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// The distributions of this computer.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Distributions {
    /// All names, also those that are not offered.
    pub names: Vec<String>,
    pub default: Option<String>,
    running: Vec<String>,
}

/// Why there is no list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Unlisted {
    /// There is no `wsl.exe`.
    NoClient,
    /// It did not answer in time.
    Silent,
    /// It failed, as when the feature is not installed, with what it said.
    Failed(String),
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|line| line.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}' || c == '\0'))
        .filter(|line| !line.is_empty())
}

impl Distributions {
    /// Reads the outcomes of [`probes`].
    ///
    /// # Errors
    /// Returns why the names could not be listed. The other two probes only add to them.
    pub fn read(names: &Outcome, default: &Outcome, running: &Outcome) -> Result<Self, Unlisted> {
        let output = match names {
            Outcome::Exited {
                code: Some(0),
                stdout,
                ..
            } => stdout,
            Outcome::NotFound => return Err(Unlisted::NoClient),
            Outcome::TimedOut => return Err(Unlisted::Silent),
            other => return Err(Unlisted::Failed(reason(other))),
        };
        let names: Vec<String> = lines(output).map(str::to_owned).collect();
        // The list with details marks the default one with `*`.
        let marked = default.output().and_then(|text| {
            let line = lines(text).find_map(|line| line.strip_prefix('*'))?;
            let line = line.trim_start();
            let fits = |name: &&String| {
                line.strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            };
            names
                .iter()
                .filter(fits)
                .max_by_key(|name| name.len())
                .cloned()
        });
        let running = running
            .output()
            .map(|text| lines(text).map(str::to_owned).collect());
        Ok(Self {
            names,
            default: marked,
            running: running.unwrap_or_default(),
        })
    }

    /// The name as `wsl.exe` writes it.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&str> {
        self.names
            .iter()
            .find(|known| same(known, name))
            .map(String::as_str)
    }

    /// Those to choose from.
    pub fn offered(&self) -> impl Iterator<Item = &str> {
        let shown = |name: &&str| !HIDDEN.iter().any(|hidden| same(hidden, name));
        self.names.iter().map(String::as_str).filter(shown)
    }

    #[must_use]
    pub fn is_running(&self, name: &str) -> bool {
        self.running.iter().any(|running| same(running, name))
    }
}

/// Whether `wsl.exe` said that there is no such distribution.
#[must_use]
pub fn is_gone(said: &str) -> bool {
    said.contains("WSL_E_DISTRO_NOT_FOUND")
}

/// Whether `wsl.exe` said that the distribution has no such user.
#[must_use]
pub fn is_unknown_user(said: &str) -> bool {
    said.contains("WSL_E_USER_NOT_FOUND")
}

/// What a failed command said, in a few lines. `wsl.exe` writes its errors to the standard
/// output.
#[must_use]
pub fn reason(outcome: &Outcome) -> String {
    let text = match outcome {
        Outcome::Exited { stdout, stderr, .. } => {
            let all = if stderr.trim().is_empty() {
                stdout
            } else {
                stderr
            };
            // The advice to file an issue is not the reason.
            let kept = lines(all).filter(|line| !line.contains("://github.com/microsoft/WSL"));
            kept.take(4).collect::<Vec<_>>().join(" ")
        }
        Outcome::Failed { message } => message.clone(),
        Outcome::NotFound | Outcome::TimedOut => String::new(),
    };
    text[..text.floor_char_boundary(400)].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exited(code: i32, stdout: &str) -> Outcome {
        Outcome::Exited {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    #[test]
    fn names_the_default_and_the_running_ones_are_read() {
        let names = exited(
            0,
            "Ubuntu-24.04\r\nUbuntu\r\nDebian Zażółć\r\ndocker-desktop\r\n\r\n",
        );
        let verbose = exited(
            0,
            "  NAZWA            STAN            WERSJA\r\n\
             * Ubuntu-24.04     Zatrzymana      2\r\n\
             \x20 Ubuntu           Uruchomiona     2\r\n",
        );
        let running = exited(0, "Ubuntu\r\n");
        let found = Distributions::read(&names, &verbose, &running).unwrap();
        assert_eq!(found.default.as_deref(), Some("Ubuntu-24.04"));
        let offered: Vec<_> = found.offered().collect();
        assert_eq!(offered, ["Ubuntu-24.04", "Ubuntu", "Debian Zażółć"]);
        // One that is not offered can still be set by hand.
        assert_eq!(found.find("Docker-Desktop"), Some("docker-desktop"));
        assert_eq!(found.find("ubuntu"), Some("Ubuntu"));
        assert!(found.is_running("UBUNTU") && !found.is_running("Ubuntu-24.04"));
    }

    #[test]
    fn a_computer_without_distributions_or_wsl_is_told_apart() {
        let none = exited(0, "");
        let failed = exited(-1, "There are none.\r\n");
        let found = Distributions::read(&none, &failed, &failed).unwrap();
        assert_eq!(found, Distributions::default());
        let message = "Not installed.\r\nRun wsl.exe --install.\r\n";
        assert_eq!(
            Distributions::read(&exited(1, message), &none, &none),
            Err(Unlisted::Failed(
                "Not installed. Run wsl.exe --install.".into()
            ))
        );
        assert_eq!(
            Distributions::read(&Outcome::NotFound, &none, &none),
            Err(Unlisted::NoClient)
        );
        assert_eq!(
            Distributions::read(&Outcome::TimedOut, &none, &none),
            Err(Unlisted::Silent)
        );
    }

    #[test]
    fn errors_are_known_by_their_codes() {
        let said = "There is no distribution with the supplied name.\r\n\
                    Error code: Wsl/Service/WSL_E_DISTRO_NOT_FOUND\r\n\
                    If this error was unexpected, see https://github.com/microsoft/WSL/issues\r\n";
        let reason = reason(&exited(-1, said));
        assert!(is_gone(&reason) && !is_unknown_user(&reason));
        assert!(!reason.contains("github"), "{reason}");
        assert!(is_unknown_user(
            "Error code: Wsl/Service/CreateInstance/WSL_E_USER_NOT_FOUND"
        ));
    }
}
