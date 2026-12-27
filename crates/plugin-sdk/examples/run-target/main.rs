//! A plugin with run targets that stay on this computer, for tests and as an example.
//!
//! Started by Neruvik without arguments it is the plugin. The commands it returns start the same
//! executable with arguments: then it is the program that Docker or SSH would be, and runs what it
//! is given. The child gets a process group of its own, as a program in a container would: ending
//! the wrapper leaves it running, and only the `--stop` command ends it.

use neruvik_plugin_sdk::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Directory, Form, FormRequest, Kind,
    Launch, Offer, Outcome, PathPair, Place, PlaceReply, PlaceRequest, Probe, Provider, Store,
    Summary, Target,
};
use neruvik_plugin_sdk::{Control, ControlKind, Panel, fields, targets};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{self, ExitCode};
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

const ID: &str = "example.run-target";
const WRAPPER: &str = "wrapper";
const RELAY: &str = "relay";
const PROFILE: &str = "profile";
const MARKER: &str = "marker";
const HOST: &str = "host";
const TOKEN: &str = "token";
const THROUGH: &str = "through";
const CREATE: &str = "create";

/// A kind with every field that a settings form can have.
mod showcase;

struct Example {
    executable: String,
}

impl Example {
    fn tool(&self, args: &[&str]) -> Command {
        Command::new(&self.executable).args(args.iter().copied())
    }

    /// The file that the target needs, in the project as the plugin's commands see it.
    fn marker(target: &Target) -> Option<String> {
        let name = target.setting(MARKER);
        let root = target.place.root.as_ref()?;
        (!name.is_empty()).then(|| format!("{root}/{name}"))
    }

    fn launch(&self, request: &CommandRequest) -> Result<Launch, String> {
        let target = &request.target;
        let root = || {
            let missing = "The project is not mapped to the place this target runs through.";
            target.place.root.clone().ok_or(missing)
        };
        let directory = match &request.directory {
            Directory::Project(path) if path == "." => Some(root()?),
            Directory::Project(path) => Some(format!("{}/{path}", root()?)),
            Directory::Absolute(path) => Some(path.clone()),
            Directory::Any => None,
        };
        let mut command = self
            .tool(&["--run", &request.run, &request.program])
            .args(request.args.iter().cloned());
        command.directory = directory;
        for (name, value) in &request.variables {
            command = command.variable(name, value);
        }
        if target.kind == WRAPPER {
            command = command
                .variable("EXAMPLE_PROFILE", profile(target))
                .variable("EXAMPLE_HOST", target.setting(HOST));
        }
        if target.secrets.contains(TOKEN) {
            command = command.secret("EXAMPLE_TOKEN", TOKEN);
        }
        let shown = if target.kind == RELAY {
            "relay"
        } else {
            "wrapper"
        };
        let display = [shown, "run", &request.program].map(str::to_owned);
        Ok(Launch {
            command,
            display: display
                .into_iter()
                .chain(request.args.iter().cloned())
                .collect(),
            stop: vec![self.tool(&["--stop", &request.run])],
            ..Launch::default()
        })
    }

    /// Why the settings cannot be used. An option in place of a host is refused.
    fn problem(target: &Target) -> Option<String> {
        target
            .setting(HOST)
            .starts_with('-')
            .then(|| "The host cannot start with a dash.".to_owned())
    }
}

/// The chosen profile. A target that was just added has none yet.
fn profile(target: &Target) -> &str {
    match target.setting(PROFILE) {
        "" => "default",
        profile => profile,
    }
}

fn text(id: &str, hint: &str, target: &Target) -> Control {
    Control {
        id: id.into(),
        kind: ControlKind::Text {
            hint: hint.into(),
            rows: 1,
            initial: target.setting(id).into(),
        },
    }
}

impl Provider for Example {
    fn kinds(&self, locale: &str) -> Vec<Kind> {
        let kind = |id: &str, name: &str, description: &str, badge: &str| Kind {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            badge: badge.into(),
            ..Kind::default()
        };
        let through_field = Some(THROUGH.into());
        vec![
            kind(WRAPPER, "Example", "Runs in a small wrapper", "E"),
            Kind {
                through_field,
                ..kind(RELAY, "Relay", "Runs through another target", "R")
            },
            Kind {
                unavailable: Some("Another system".into()),
                ..kind("absent", "Absent", "Not on this computer", "A")
            },
            showcase::kind(locale),
        ]
    }

    fn form(&self, request: &FormRequest) -> Result<Form, String> {
        let target = &request.target;
        if target.kind == showcase::KIND {
            return Ok(showcase::form(self, request));
        }
        if target.kind == RELAY {
            let through = fields::target(THROUGH, "Run through")
                .description("Where this target runs its programs")
                .refresh();
            let view = Panel::new(RELAY, 1).field(through).build();
            return Ok(Form {
                view: Some(view),
                summary: Summary {
                    title: "A program started by another target".into(),
                    step: "relay".into(),
                    ..Summary::default()
                },
                ..Form::default()
            });
        }
        let mut probes = Vec::new();
        let chosen = profile(target).to_owned();
        let mut options: Vec<&str> = Vec::new();
        if let Some(outcome) = target.result("profiles") {
            options.extend(outcome.output().unwrap_or_default().lines());
        } else {
            probes.push(Probe::new("profiles", self.tool(&["--profiles"])));
        }
        if !options.contains(&chosen.as_str()) {
            options.insert(0, &chosen);
        }
        let chosen_variant = chosen.clone();
        let options = options.into_iter().map(str::to_owned).collect();
        if request.action.as_deref() == Some(CREATE)
            && target.result(CREATE).is_none()
            && let Some(path) = Self::marker(target)
        {
            probes.push(Probe {
                effect: true,
                ..Probe::new(CREATE, self.tool(&["--create", &path]))
            });
        }
        let profile = ControlKind::Select {
            options,
            initial: chosen,
        };
        let create = ControlKind::Button {
            label: "Create file".into(),
        };
        let control = |id: &str, kind| Control {
            id: id.into(),
            kind,
        };
        let view = Panel::new(WRAPPER, 1)
            .section("profile-row", "Profile", vec![control(PROFILE, profile)])
            .section(
                "marker-row",
                "Needed file",
                vec![
                    text(MARKER, "In the project", target),
                    control(CREATE, create),
                ],
            )
            .section(
                "host-row",
                "Host",
                vec![text(HOST, "Only on this computer", target)],
            )
            .section("token-row", "Token", vec![text(TOKEN, "Secret", target)])
            .build();
        Ok(Form {
            view: Some(view),
            stores: BTreeMap::from([
                (HOST.to_owned(), Store::Computer),
                (TOKEN.to_owned(), Store::Secret),
            ]),
            summary: Summary {
                title: "A small wrapper on this computer".into(),
                variant: chosen_variant,
                step: "wrapper".into(),
            },
            paths: target
                .place
                .root
                .iter()
                .map(|root| PathPair {
                    project: ".".into(),
                    target: root.clone(),
                    origin: "from the project".into(),
                })
                .collect(),
            probes,
        })
    }

    fn check(&self, request: &CheckRequest) -> Check {
        let target = &request.target;
        let failed = |message: String| Check::Failed {
            message,
            offer: None,
        };
        if let Some(message) = Self::problem(target) {
            return failed(message);
        }
        let ready = Check::Ok {
            detail: String::new(),
        };
        let Some(path) = Self::marker(target) else {
            return ready;
        };
        match target.result("marker") {
            None => Check::Probes {
                probes: vec![Probe::new("marker", self.tool(&["--check", &path]))],
            },
            Some(Outcome::Exited { code: Some(0), .. }) => ready,
            Some(Outcome::Exited { .. }) => Check::Failed {
                message: format!("The file {} is missing.", target.setting(MARKER)),
                offer: Some(Offer {
                    action: CREATE.into(),
                    label: "Create it".into(),
                }),
            },
            Some(Outcome::NotFound) => failed("The wrapper is not installed.".into()),
            Some(Outcome::TimedOut) => failed("The wrapper does not answer.".into()),
            Some(Outcome::Failed { message }) => failed(message.clone()),
        }
    }

    /// Programs start where this target's commands do, so it is the same place.
    fn place(&self, request: &PlaceRequest) -> PlaceReply {
        PlaceReply::Known(Place {
            at: Some("in a wrapper".into()),
            ..request.target.place.clone()
        })
    }

    fn command(&self, request: &CommandRequest) -> CommandReply {
        // What only helps to show another target is no reason to do more than look.
        let check = CheckRequest {
            asked: request.asked,
            target: request.target.clone(),
        };
        if request.target.kind == WRAPPER {
            match self.check(&check) {
                Check::Probes { probes } => return CommandReply::Probes { probes },
                Check::Failed { message, .. } => return CommandReply::Failed { message },
                Check::Ok { .. } => {}
            }
        }
        match self.launch(request) {
            Ok(launch) => CommandReply::Launch(launch),
            Err(message) => CommandReply::Failed { message },
        }
    }
}

/// Where the process of a run is noted for `--stop`.
fn note(run: &str) -> io::Result<PathBuf> {
    if run.is_empty() || !run.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(io::Error::other("invalid run"));
    }
    Ok(env::temp_dir().join(format!("neruvik-example-target-{run}")))
}

fn run(run: &str, program: &str, args: &[String]) -> io::Result<ExitCode> {
    let note = note(run)?;
    let mut command = process::Command::new(program);
    command.args(args).env("EXAMPLE_TARGET", "wrapped");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    fs::write(&note, child.id().to_string())?;
    let status = child.wait()?;
    fs::remove_file(note)?;
    let code = status.code().and_then(|code| u8::try_from(code).ok());
    Ok(code.map_or(ExitCode::FAILURE, ExitCode::from))
}

/// Ends the process group of a run: asks first, and kills it after two seconds.
fn stop(run: &str) -> io::Result<()> {
    let note = note(run)?;
    let wait = Instant::now() + Duration::from_millis(500);
    let process = loop {
        match fs::read_to_string(&note) {
            Ok(process) if !process.is_empty() => break process,
            _ if Instant::now() > wait => return Ok(()),
            _ => thread::sleep(Duration::from_millis(20)),
        }
    };
    if cfg!(windows) {
        process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &process])
            .output()?;
        return Ok(());
    }
    let signal = |name: &str| {
        process::Command::new("kill")
            .args([name, "--", &format!("-{process}")])
            .output()
            .is_ok_and(|output| output.status.success())
    };
    signal("-TERM");
    let deadline = Instant::now() + Duration::from_secs(2);
    while signal("-0") {
        if Instant::now() > deadline {
            signal("-KILL");
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn act(args: &[String]) -> io::Result<ExitCode> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let success = match words.as_slice() {
        ["--run", id, program, ..] => return run(id, program, &args[3..]),
        ["--stop", id] => stop(id).is_ok(),
        ["--profiles"] => {
            print!("default\nsecond\n");
            true
        }
        ["--names"] => {
            print!("{}", showcase::NAMES);
            true
        }
        // As an engine that does not answer.
        ["--no-names"] => {
            thread::sleep(Duration::from_millis(400));
            false
        }
        ["--check", path] => fs::exists(path)?,
        ["--create", path] => fs::write(path, "").is_ok(),
        _ => false,
    };
    Ok(ExitCode::from(u8::from(!success)))
}

fn main() -> io::Result<ExitCode> {
    let args: Vec<String> = env::args().skip(1).collect();
    if !args.is_empty() {
        return act(&args);
    }
    let executable = env::current_exe()?.to_string_lossy().into_owned();
    targets::serve(ID, Example { executable })?;
    Ok(ExitCode::SUCCESS)
}
