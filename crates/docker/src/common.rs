//! What the plugins with containers share: the directory and the user of a program, why it
//! cannot run in a container that is running, and what exit codes of `exec` mean.

use crate::client;
use crate::process::{self, Lack};
use neruvik_plugin_sdk::targets::{
    CommandReply, CommandRequest, Exit, Launch, Os, Outcome, Place, PlaceReply, PlaceRequest,
    Probe, Target,
};
use neruvik_posix_target::paths;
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
    paths::directory(&request.directory, own, &request.paths).map_err(|path| {
        let locale = &target.locale;
        t!("docker.error.unmapped", locale = locale, path = path).into_owned()
    })
}

/// What a container is for a target that runs through it. `problem` is why its directory cannot
/// be used.
pub(crate) fn place(request: &PlaceRequest, problem: Option<String>) -> PlaceReply {
    if let Some(message) = problem {
        return PlaceReply::Failed { message };
    }
    let target = &request.target;
    PlaceReply::Known(Place {
        root: paths::root(target.setting(DIRECTORY), &request.paths),
        os: Some(Os::Linux),
        at: Some(text("docker.at", target)),
        ..Place::default()
    })
}

/// The title of a target that uses a container which is running. `here`, `at` and `elsewhere` are
/// its texts for this computer, for a place that has a name, and for any other.
pub(crate) fn title(target: &Target, here: &str, at: &str, elsewhere: &str) -> String {
    let through = !target.setting(client::THROUGH).is_empty();
    match &target.place.at {
        _ if client::is_remote(target) => text(elsewhere, target),
        Some(place) => t!(at, locale = &target.locale, at = place).into_owned(),
        None if through => text(elsewhere, target),
        None => text(here, target),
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

/// The answer with a command, which makes a container when it is `new`. Nobody asked for one when
/// the choices of a target that runs through this one are only shown: its image could have to be
/// downloaded, and starts a program. So that command is a probe with an effect, which waits for a
/// run or a check.
pub(crate) fn launched(request: &CommandRequest, new: bool, launch: Launch) -> CommandReply {
    if !new || request.asked || request.preview {
        return CommandReply::Launch(launch);
    }
    let mut probe = Probe::new("new_container", launch.command);
    probe.effect = true;
    CommandReply::Probes {
        probes: vec![probe],
    }
}

/// What the exit codes mean that `exec` shares with programs.
pub(crate) fn exec_exits(request: &CommandRequest) -> Vec<Exit> {
    let locale = &request.target.locale;
    let program = &request.program[..request.program.floor_char_boundary(200)];
    let exit = |code, message: std::borrow::Cow<'_, str>| Exit {
        code,
        message: message.into_owned(),
        stderr: String::new(),
        client: false,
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
