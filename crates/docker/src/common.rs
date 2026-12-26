//! What the plugins with containers share: the directory and the user of a program, why it
//! cannot run in a container that is running, and what exit codes of `exec` mean.

use crate::client;
use crate::paths;
use crate::process::{self, Lack};
use neruvik_plugin_sdk::targets::{CommandRequest, Directory, Exit, Outcome, Target};
use rust_i18n::t;

/// The settings that every kind of container has.
pub const USER: &str = "user";
pub const DIRECTORY: &str = "directory";

pub(crate) fn text(key: &str, target: &Target) -> String {
    t!(key, locale = &target.locale).into_owned()
}

/// Where a program starts in a container that has the project itself. The directory of the target
/// is that of the project, and what is below follows the pairs of paths. Empty is the
/// container's own directory.
pub(crate) fn mapped_directory(request: &CommandRequest) -> Result<String, String> {
    let target = &request.target;
    let own = target.setting(DIRECTORY);
    let path = match &request.directory {
        Directory::Any => return Ok(String::new()),
        Directory::Absolute(path) => return Ok(path.clone()),
        Directory::Project(path) => paths::plain(path),
    };
    if path == "." && !own.is_empty() {
        return Ok(own.to_owned());
    }
    if let Some(mapped) = paths::map(&request.paths, path) {
        return Ok(mapped);
    }
    match (path, own) {
        (".", _) => Ok(String::new()),
        (_, "") => {
            let locale = &target.locale;
            Err(t!("docker.error.unmapped", locale = locale, path = path).into_owned())
        }
        (path, own) => Ok(paths::join(own, path)),
    }
}

/// Why a program cannot run in the container `name`, from what [`process::ready`] found there.
pub(crate) fn unready(
    outcome: &Outcome,
    name: &str,
    directory: &str,
    target: &Target,
) -> Option<String> {
    let locale = &target.locale;
    Some(match process::lack(outcome)? {
        Lack::Shell => t!("docker.error.shell", locale = locale, name = name).into_owned(),
        Lack::Directory => t!(
            "docker.error.missing_directory",
            locale = locale,
            directory = directory
        )
        .into_owned(),
        Lack::User => {
            let user = target.setting(USER);
            t!("docker.error.user", locale = locale, user = user).into_owned()
        }
        Lack::Other => {
            let reason = match outcome {
                Outcome::Exited { stderr, .. } => client::reason(stderr),
                _ => client::refusal(outcome, locale).unwrap_or_default(),
            };
            t!(
                "docker.error.exec",
                locale = locale,
                name = name,
                reason = reason
            )
            .into_owned()
        }
    })
}

/// What the exit codes mean that `exec` shares with programs.
pub(crate) fn exec_exits(request: &CommandRequest) -> Vec<Exit> {
    let locale = &request.target.locale;
    let program = &request.program[..request.program.floor_char_boundary(200)];
    let exit = |code, message: std::borrow::Cow<'_, str>| Exit {
        code,
        message: message.into_owned(),
    };
    vec![
        exit(
            126,
            t!("docker.exit.not_run", locale = locale, program = program),
        ),
        exit(
            127,
            t!("docker.exit.not_found", locale = locale, program = program),
        ),
    ]
}
