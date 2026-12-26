//! Variables of the environment for a program in a container.

use neruvik_plugin_sdk::targets::Command;
use std::collections::BTreeMap;

/// Variables that the client of Docker, or the system that starts it, reads itself. With the
/// value of the program they would send it to another engine or keep it from starting.
const OWN: &[&str] = &[
    "ALL_PROXY",
    "APPDATA",
    "COMSPEC",
    "FTP_PROXY",
    "HOME",
    "HOMEDRIVE",
    "HOMEPATH",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "LOCALAPPDATA",
    "NO_PROXY",
    "PATH",
    "PATHEXT",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "USERPROFILE",
    "WINDIR",
];
const OWN_PREFIXES: &[&str] = &[
    "BUILDKIT_",
    "BUILDX_",
    "COMPOSE_",
    "DOCKER_",
    "DYLD_",
    "GODEBUG",
    "LD_",
    "OTEL_",
    "SSH_",
    "SSL_CERT_",
    "XDG_",
];

fn is_own(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    OWN.contains(&name.as_str()) || OWN_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// Adds `-e` options for the variables. Only names are arguments, which others can read; the
/// client takes the values from its own environment. A variable that the client would obey itself
/// is the exception: its value is an argument.
#[must_use]
pub fn pass(command: Command, variables: &BTreeMap<String, String>) -> Command {
    pass_but(command, variables, &[])
}

/// The same, where `read` names more variables that the client would take for itself, such as
/// those that a Compose file interpolates.
#[must_use]
pub fn pass_but(
    mut command: Command,
    variables: &BTreeMap<String, String>,
    read: &[String],
) -> Command {
    for (name, value) in variables {
        command = if is_own(name) || read.contains(name) {
            command.args(["-e".to_owned(), format!("{name}={value}")])
        } else {
            command.args(["-e", name]).variable(name, value)
        };
    }
    command
}

/// The same options as the editor shows them, without values.
pub fn shown(variables: &BTreeMap<String, String>) -> impl Iterator<Item = String> {
    let option = |name: &String| ["-e".to_owned(), name.clone()];
    variables.keys().flat_map(option)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_sdk::targets::Value;

    #[test]
    fn values_stay_out_of_the_arguments_unless_the_client_would_obey_them() {
        let variables = BTreeMap::from(
            [
                ("APP_ENV", "test $HOME\n'x'"),
                ("DOCKER_HOST", "tcp://db:1"),
                ("EMPTY", ""),
                ("Path", "/bin"),
                ("http_proxy", "http://proxy"),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned())),
        );
        let command = pass(Command::new("docker"), &variables);
        assert_eq!(
            command.args,
            [
                "-e",
                "APP_ENV",
                "-e",
                "DOCKER_HOST=tcp://db:1",
                "-e",
                "EMPTY",
                "-e",
                "Path=/bin",
                "-e",
                "http_proxy=http://proxy",
            ]
        );
        let own: Vec<_> = command.variables.into_iter().collect();
        assert_eq!(
            own,
            [
                ("APP_ENV".to_owned(), Value::Text("test $HOME\n'x'".into())),
                ("EMPTY".to_owned(), Value::Text(String::new())),
            ]
        );
        let shown: Vec<_> = shown(&variables).collect();
        assert!(!shown.concat().contains("tcp"));
        assert_eq!(shown.len(), 10);
    }
}
