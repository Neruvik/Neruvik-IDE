use super::*;
use neruvik_plugin_api::targets::{PathPair, Store};
use std::cell::Cell;

/// Plugins in this test wrap a command as `<plugin> run <token> <program> <args>`, stop it with
/// `<plugin> stop <token>`, and show it without the token.
#[derive(Default)]
struct Fake {
    /// What the plugin asks before it answers: probes by plugin.
    probes: BTreeMap<String, Vec<Probe>>,
    /// Asks for something new each time.
    endless: Option<String>,
    secret: Option<String>,
    failing: Option<String>,
    /// Refuses commands that will run, as a plugin whose host does not answer.
    unreachable: Option<String>,
    /// The pairs of paths that each plugin finds.
    found: Vec<PathPair>,
    /// The client of `outer` tells a lost connection from an end of its program.
    loses: bool,
    /// How the commands of probes end, by a text in them.
    ends: Vec<(&'static str, Outcome)>,
    /// The commands that were asked for, with whether they were only to be shown.
    previews: RefCell<Vec<(String, String, bool)>>,
    /// The same with whether the person asked for what they are for.
    askers: RefCell<Vec<(String, bool)>>,
    /// The value of `host` in the questions that can lead to something.
    hosts: RefCell<Vec<(String, String)>>,
    directories: RefCell<Vec<(String, Directory)>>,
    ran: RefCell<Vec<String>>,
    limits: RefCell<Vec<Duration>>,
    asked: Cell<usize>,
    placed: Cell<usize>,
}

/// The words of a command. Its program is only a name here: one that happens to be installed was
/// resolved to its path, such as `C:\Program Files\Git\usr\bin\start.exe`.
fn line(command: &std::process::Command) -> String {
    let program = std::path::Path::new(command.get_program());
    std::iter::once(program.file_stem().unwrap_or_default())
        .chain(command.get_args())
        .map(|word| word.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Fake {
    fn missing(&self, plugin: &str, target: &Request) -> Vec<Probe> {
        if target.place != Place::default() {
            let host = target.setting("host").to_owned();
            self.hosts.borrow_mut().push((plugin.to_owned(), host));
        }
        if self.endless.as_deref() == Some(plugin) {
            self.asked.set(self.asked.get() + 1);
            let command = Command::new("ask").arg(self.asked.get().to_string());
            return vec![Probe::new("again", command)];
        }
        let wanted = self.probes.get(plugin).into_iter().flatten();
        wanted
            .filter(|probe| target.result(&probe.id).is_none())
            .cloned()
            .collect()
    }
}

impl Host for Fake {
    fn kinds(&self, plugin: &str) -> Result<Vec<Kind>, PluginError> {
        if plugin == "gone" {
            let absence = crate::run_targets::plugins::Absence::Disabled;
            return Err(PluginError::Absent(absence));
        }
        Ok(vec![Kind {
            id: "kind".into(),
            name: plugin.into(),
            badge: "K".into(),
            through_field: Some("through".into()),
            ..Kind::default()
        }])
    }

    fn form(&self, plugin: &str, request: &FormRequest) -> Result<Form, PluginError> {
        // Without a place it is only asked where its fields are kept.
        if request.target.place != Place::default() {
            self.asked.set(self.asked.get() + 1);
        }
        Ok(Form {
            stores: BTreeMap::from([("host".into(), Store::Computer)]),
            probes: self.missing(plugin, &request.target),
            paths: self.found.clone(),
            ..Form::default()
        })
    }

    fn check(&self, plugin: &str, request: &CheckRequest) -> Result<Check, PluginError> {
        let probes = self.missing(plugin, &request.target);
        Ok(if self.failing.as_deref() == Some(plugin) {
            Check::Failed {
                message: "No answer".into(),
                offer: None,
            }
        } else if probes.is_empty() {
            Check::Ok {
                detail: String::new(),
            }
        } else {
            Check::Probes { probes }
        })
    }

    fn place(&self, plugin: &str, request: &PlaceRequest) -> Result<PlaceReply, PluginError> {
        let own = request.paths.iter().find(|pair| pair.origin.is_empty());
        self.placed.set(self.placed.get() + 1);
        let nested = request.target.place.at.as_deref().unwrap_or("here");
        Ok(PlaceReply::Known(Place {
            root: own.map(|pair| pair.target.clone()),
            at: Some(format!("in {plugin} {nested}")),
            ..Place::default()
        }))
    }

    fn command(&self, plugin: &str, request: &CommandRequest) -> Result<CommandReply, PluginError> {
        let asked = (plugin.to_owned(), request.program.clone(), request.preview);
        self.previews.borrow_mut().push(asked);
        self.askers
            .borrow_mut()
            .push((plugin.to_owned(), request.asked));
        let started = (request.program.clone(), request.directory.clone());
        self.directories.borrow_mut().push(started);
        if self.unreachable.as_deref() == Some(plugin) && !request.preview {
            return Ok(CommandReply::Failed {
                message: "No answer".into(),
            });
        }
        let probes = self.missing(plugin, &request.target);
        if !probes.is_empty() {
            return Ok(CommandReply::Probes { probes });
        }
        let mut command = Command::new(plugin)
            .args(["run", &request.run, &request.program])
            .args(request.args.clone());
        if plugin == "inner" {
            command.directory = request.target.place.root.clone();
        }
        if let Some(field) = self.secret.as_ref().filter(|_| plugin == "inner") {
            command = command.secret("TOKEN", field);
        }
        let shown = [plugin, "run", &request.program].map(str::to_owned);
        let lost = Exit {
            code: 255,
            message: "No answer".into(),
            stderr: "closed by remote host".into(),
            client: false,
        };
        let own = [
            (127, "not found"),
            (if plugin == "inner" { 126 } else { 255 }, "own"),
        ];
        let own = own.map(|(code, text)| Exit {
            code,
            message: format!("{plugin} {text}"),
            stderr: String::new(),
            client: false,
        });
        let lost = (self.loses && plugin == "outer").then_some(lost);
        Ok(CommandReply::Launch(Launch {
            command,
            display: shown.into_iter().chain(request.args.clone()).collect(),
            stop: vec![Command::new(plugin).args(["stop", &request.run])],
            cleanup: if plugin == "inner" {
                vec![Command::new(plugin).args(["clean", &request.run])]
            } else {
                Vec::new()
            },
            exits: lost.into_iter().chain(own).collect(),
        }))
    }

    fn run(&self, commands: Vec<(Runnable, Duration)>) -> Vec<Outcome> {
        let run = |(runnable, limit): (Runnable, Duration)| {
            let line = line(&runnable.program.command);
            self.limits.borrow_mut().push(limit);
            let end = self.ends.iter().find(|(text, _)| line.contains(text));
            self.ran.borrow_mut().push(line.clone());
            if let Some((_, outcome)) = end {
                return outcome.clone();
            }
            Outcome::Exited {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }
        };
        commands.into_iter().map(run).collect()
    }

    fn secret(&self, target: &Saved, field: &str) -> Result<String, String> {
        let target = &target.id;
        Ok(format!("{target}-{field}-value"))
    }

    fn cancelled(&self) -> bool {
        false
    }
}

fn target(id: &str, plugin: &str, through: &str) -> Target {
    Target {
        saved: Saved {
            id: id.into(),
            name: id.to_uppercase(),
            plugin: plugin.into(),
            kind: "kind".into(),
            kind_name: "Kind".into(),
            settings: BTreeMap::from([("through".into(), through.into())]),
            paths: vec![PathPair {
                project: ".".into(),
                target: format!("/in/{id}"),
                ..PathPair::default()
            }],
            ..Saved::default()
        },
        ..Target::default()
    }
}

/// `app` runs through `build`.
fn two() -> Vec<Target> {
    vec![
        target("app", "inner", "build"),
        target("build", "outer", ""),
    ]
}

fn program() -> Invocation {
    Invocation {
        program: "php".into(),
        args: vec!["test".into()],
        directory: Directory::Project(".".into()),
        variables: BTreeMap::new(),
    }
}

fn message(result: Result<Ready, Failure>) -> String {
    result
        .map(|ready| line(&ready.program.command))
        .unwrap_err()
        .to_string()
}

fn root() -> &'static Path {
    Path::new("/project")
}

#[test]
fn a_target_through_another_is_wrapped_twice_and_stopped_from_the_far_end() {
    let (fake, targets) = (Fake::default(), two());
    let engine = Engine::new(root(), &targets, &fake, true);
    let ready = engine.prepare("app", &program()).unwrap();
    let command = line(&ready.program.command);
    let words: Vec<&str> = command.split(' ').collect();
    let [_, _, outer, _, _, inner, ..] = words[..] else {
        panic!("{command}")
    };
    assert_eq!(
        command,
        format!("outer run {outer} inner run {inner} php test")
    );
    assert_eq!(ready.display.join(" "), "outer run inner run php test");
    let stops: Vec<_> = ready
        .stops
        .0
        .iter()
        .flat_map(|stop| &stop.before)
        .map(|program| line(&program.command))
        .collect();
    assert_eq!(stops.len(), 2, "{stops:?}");
    assert!(
        stops[0].ends_with(&format!("inner stop {inner}")),
        "{stops:?}"
    );
    assert!(stops[0].starts_with("outer run "), "{stops:?}");
    assert_eq!(stops[1], format!("outer stop {outer}"));
    // The command that stops has a mark of its own: it must not be stopped with the program.
    assert!(!stops[0].contains(outer) && inner != outer);

    // Only the target with a cleanup makes up for a stop command that failed. One that has to
    // be reached first gets more time.
    let [far, close] = &ready.stops.0[..] else {
        panic!("one for each target")
    };
    assert!(close.after.is_empty() && far.limit > close.limit);
    let [cleanup] = &far.after[..] else {
        panic!("one cleanup")
    };
    assert!(line(&cleanup.command).starts_with("outer run "));
    assert!(line(&cleanup.command).ends_with(&format!("inner clean {inner}")));
    let exits: Vec<_> = ready
        .exits
        .iter()
        .map(|known| (known.exit.code, known.exit.message.as_str()))
        .collect();
    let expected = [
        (127, "inner not found"),
        (126, "inner own"),
        (255, "outer own"),
    ];
    assert_eq!(exits, expected);
    let told = ready
        .exits
        .into_iter()
        .map(|known| known.told("APP").message);
    let told: Vec<_> = told.collect();
    assert_eq!(told, ["inner not found", "inner own", "BUILD: outer own"]);
}

#[test]
fn circles_and_long_ways_are_refused() {
    let fake = Fake::default();
    let circle = [target("a", "x", "b"), target("b", "x", "a")];
    let engine = Engine::new(root(), &circle, &fake, true);
    let expected = format!("B: {}", t!("targets.error.cycle"));
    assert_eq!(message(engine.prepare("a", &program())), expected);

    let long: Vec<_> = (0..=MAX_DEPTH)
        .map(|n| target(&n.to_string(), "x", &(n + 1).to_string()))
        .collect();
    let engine = Engine::new(root(), &long, &fake, true);
    let expected = format!("7: {}", t!("targets.error.depth", count = MAX_DEPTH));
    assert_eq!(message(engine.prepare("0", &program())), expected);
}

#[test]
fn a_target_that_cannot_be_used_is_an_error_with_its_name() {
    let fake = Fake::default();
    let targets = [target("app", "inner", "old"), target("off", "gone", "")];
    let engine = Engine::new(root(), &targets, &fake, true);
    let missing = t!("targets.error.missing");
    assert_eq!(
        message(engine.prepare("app", &program())),
        format!("APP: {missing}")
    );
    assert_eq!(message(engine.prepare("nothing", &program())), missing);
    let disabled = t!("targets.error.plugin_disabled", name = "Kind");
    assert_eq!(
        message(engine.prepare("off", &program())),
        format!("OFF: {disabled}")
    );
}

#[test]
fn probes_run_where_the_target_runs_and_only_once() {
    let probe = Probe::new("list", Command::new("docker").arg("ps"));
    let fake = Fake {
        probes: BTreeMap::from([("inner".into(), vec![probe])]),
        ..Fake::default()
    };
    let targets = two();
    let engine = Engine::new(root(), &targets, &fake, true);
    engine.prepare("app", &program()).unwrap();
    engine.prepare("app", &program()).unwrap();
    let ran = fake.ran.borrow();
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert!(ran[0].starts_with("outer run ") && ran[0].ends_with(" docker ps"));
}

#[test]
fn what_changes_something_needs_a_run_or_an_action() {
    let up = Probe {
        effect: true,
        ..Probe::new("up", Command::new("start"))
    };
    let fake = Fake {
        probes: BTreeMap::from([("inner".into(), vec![up])]),
        ..Fake::default()
    };
    let targets = [target("app", "inner", "")];
    let look = Engine::new(root(), &targets, &fake, false);
    let refused = format!("APP: {}", t!("targets.error.effect"));
    assert_eq!(message(look.prepare("app", &program())), refused);
    assert!(look.form("app", None, None, &mut |_| {}).is_err());
    assert!(fake.ran.borrow().is_empty());
    look.form("app", None, Some("start"), &mut |_| {}).unwrap();
    let run = Engine::new(root(), &targets, &fake, true);
    run.prepare("app", &program()).unwrap();
    assert_eq!(*fake.ran.borrow(), ["start", "start"]);
}

#[test]
fn a_plugin_that_never_answers_is_given_up() {
    let fake = Fake {
        endless: Some("inner".into()),
        ..Fake::default()
    };
    let targets = [target("app", "inner", "")];
    let engine = Engine::new(root(), &targets, &fake, true);
    let rounds = format!("APP: {}", t!("targets.error.rounds"));
    assert_eq!(message(engine.prepare("app", &program())), rounds);
    assert!(fake.ran.borrow().len() <= MAX_ROUNDS + 1);
}

#[test]
fn input_goes_to_the_program_here_and_through_no_other_target() {
    let input = Command::new("client").input("export A='b'\n");
    let (fake, targets) = (Fake::default(), two());
    let engine = Engine::new(root(), &targets, &fake, true);
    let ready = engine.local(&[&targets[1]], &input, false).unwrap();
    assert_eq!(ready.program.input, input.input);
    assert!(!line(&ready.program.command).contains("export"));
    let refused = message(engine.local(&[&targets[0], &targets[1]], &input, false));
    let expected = t!("targets.error.input_through", through = "BUILD");
    assert_eq!(refused, format!("APP: {expected}"));
}

#[test]
fn a_secret_goes_to_the_environment_here_and_nowhere_else() {
    let fake = Fake {
        secret: Some("token".into()),
        ..Fake::default()
    };
    let direct = [target("app", "inner", "")];
    let ready = Engine::new(root(), &direct, &fake, true)
        .prepare("app", &program())
        .unwrap();
    let value = "app-token-value";
    let mut variables = ready.program.command.get_envs();
    assert!(variables.any(|(name, text)| name == "TOKEN" && text == Some(value.as_ref())));
    assert!(!line(&ready.program.command).contains(value));
    assert!(!ready.display.join(" ").contains(value));

    let through = two();
    let refused = message(Engine::new(root(), &through, &fake, true).prepare("app", &program()));
    let expected = t!("targets.error.secret_through", through = "BUILD");
    assert_eq!(refused, format!("APP: {expected}"));
}

#[test]
fn steps_after_a_failed_one_are_not_checked() {
    let fake = Fake {
        failing: Some("outer".into()),
        ..Fake::default()
    };
    let targets = two();
    let engine = Engine::new(root(), &targets, &fake, false);
    let mut states = vec![StepState::Unknown; 2];
    engine.check("app", false, &mut |step, state| states[step] = state);
    assert_eq!(states[0], StepState::Skipped);
    let StepState::Failed(failure) = &states[1] else {
        panic!("{states:?}")
    };
    assert_eq!(failure.to_string(), "BUILD: No answer");

    let engine = Engine::new(root(), &targets[1..], &fake, false);
    let place = engine.place(&engine.chain("build").unwrap());
    assert_eq!(place.unwrap().root.as_deref(), Some("/project"));
    let engine = Engine::new(root(), &targets, &fake, false);
    let place = engine.place(&engine.chain("app").unwrap());
    assert_eq!(place.unwrap().root.as_deref(), Some("/in/build"));
}

#[test]
fn a_broken_way_keeps_the_form_and_names_the_step_at_fault() {
    let list = Probe::new("list", Command::new("docker"));
    let fake = Fake {
        probes: BTreeMap::from([("inner".into(), vec![list])]),
        ..Fake::default()
    };
    let through = |through: &str| target("app", "inner", through);
    for (targets, at_fault, name) in [
        (vec![through("nowhere")], 0, "APP"),
        (vec![through("off"), target("off", "gone", "")], 1, "OFF"),
        (vec![through("b"), target("b", "outer", "app")], 1, "B"),
    ] {
        let engine = Engine::new(root(), &targets, &fake, false);
        let (_, broken) = engine.form("app", None, None, &mut |_| {}).unwrap();
        let Some(Failure::Failed { name: named, .. }) = broken else {
            panic!("{broken:?}")
        };
        assert_eq!(named, name);
        let mut states = vec![StepState::Unknown; 2];
        engine.check("app", false, &mut |step, state| states[step] = state);
        assert!(
            matches!(states[at_fault], StepState::Failed(_)),
            "{states:?}"
        );
        if at_fault > 0 {
            assert_eq!(states[0], StepState::Skipped);
        }
    }
    assert!(fake.ran.borrow().is_empty(), "nothing runs here instead");
}

#[test]
fn a_form_is_described_also_when_its_probes_cannot_be_run() {
    let list = Probe::new("list", Command::new("docker").secret("TOKEN", "token"));
    let fake = Fake {
        probes: BTreeMap::from([("inner".into(), vec![list])]),
        ..Fake::default()
    };
    let targets = [
        target("app", "inner", "build"),
        target("build", "outer", ""),
    ];
    let engine = Engine::new(root(), &targets, &fake, false);
    let (form, broken) = engine.form("app", None, None, &mut |_| {}).unwrap();
    assert_eq!((form.probes.len(), broken), (0, None));
    assert_eq!(fake.asked.get(), 2, "the plugin hears of the failure");
    assert!(fake.ran.borrow().is_empty());
    // A run ends with the reason instead.
    let refused = message(engine.prepare("app", &program()));
    let reason = t!("targets.error.secret_through", through = "BUILD");
    assert_eq!(refused, format!("APP: {reason}"));
}

#[test]
fn a_plugin_can_read_again_after_it_changed_something() {
    /// Lists, starts what is missing, and lists again.
    struct Service(RefCell<Vec<String>>);
    impl Service {
        fn up(&self) -> bool {
            self.0.borrow().iter().any(|line| line == "up")
        }
    }
    impl Host for Service {
        fn kinds(&self, plugin: &str) -> Result<Vec<Kind>, PluginError> {
            Fake::default().kinds(plugin)
        }
        fn form(&self, _: &str, _: &FormRequest) -> Result<Form, PluginError> {
            Ok(Form::default())
        }
        fn check(&self, _: &str, _: &CheckRequest) -> Result<Check, PluginError> {
            Err(PluginError::Crashed)
        }
        fn place(&self, _: &str, _: &PlaceRequest) -> Result<PlaceReply, PluginError> {
            Err(PluginError::Crashed)
        }
        fn command(&self, _: &str, request: &CommandRequest) -> Result<CommandReply, PluginError> {
            let list = Probe::new("list", Command::new("list"));
            let up = Probe {
                effect: true,
                ..Probe::new("up", Command::new("up"))
            };
            let reply = |probes| Ok(CommandReply::Probes { probes });
            match request.target.result("list").and_then(Outcome::output) {
                None => reply(vec![list]),
                Some("down") => reply(vec![up]),
                Some(_) => Ok(CommandReply::Launch(Launch {
                    command: Command::new("run"),
                    display: vec!["run".into()],
                    stop: vec![],
                    ..Launch::default()
                })),
            }
        }
        fn run(&self, commands: Vec<(Runnable, Duration)>) -> Vec<Outcome> {
            let run = |(runnable, _): (Runnable, Duration)| {
                let stdout = if self.up() { "ready" } else { "down" };
                self.0.borrow_mut().push(line(&runnable.program.command));
                Outcome::Exited {
                    code: Some(0),
                    stdout: stdout.into(),
                    stderr: String::new(),
                }
            };
            commands.into_iter().map(run).collect()
        }
        fn secret(&self, _: &Saved, _: &str) -> Result<String, String> {
            Err(String::new())
        }
        fn cancelled(&self) -> bool {
            false
        }
    }
    let service = Service(RefCell::default());
    let targets = [target("app", "inner", "")];
    let engine = Engine::new(root(), &targets, &service, true);
    engine.prepare("app", &program()).unwrap();
    assert_eq!(*service.0.borrow(), ["list", "up", "list"]);
}

/// `app` through `build`, where `inner` looks for something first.
fn looking() -> Fake {
    let list = Probe::new("list", Command::new("docker").arg("ps"));
    Fake {
        probes: BTreeMap::from([("inner".into(), vec![list])]),
        ..Fake::default()
    }
}

fn states(engine: &Engine<'_>, asked: bool) -> Vec<StepState> {
    let mut states = vec![StepState::Unknown; 2];
    engine.check("app", asked, &mut |step, state| states[step] = state);
    states
}

#[test]
fn a_target_says_itself_where_it_has_the_project() {
    let (fake, mut targets) = (Fake::default(), two());
    targets.push(target("far", "inner", "app"));
    let engine = Engine::new(root(), &targets, &fake, true);
    let chain = engine.chain("far").unwrap();
    let place = engine.place(&chain).unwrap();
    assert_eq!(place.name.as_deref(), Some("APP"));
    assert_eq!(place.at.as_deref(), Some("in inner in outer here"));
    assert_eq!(engine.place(&chain).unwrap(), place);
    assert_eq!(fake.placed.get(), 2, "each target is asked once");

    // What a plugin found once can come from another computer. It decides about it, not the core.
    targets[1].saved.paths[0].origin = "found".into();
    let engine = Engine::new(root(), &targets, &fake, true);
    let chain = engine.chain("app").unwrap();
    assert_eq!(engine.place(&chain).unwrap().root, None);
}

#[test]
fn every_target_on_the_way_hears_whether_the_person_asked() {
    // The commands that run for a look too: those for what the farther target reads.
    let askers = |effects: bool, ask: &dyn Fn(&Engine<'_>)| {
        let (fake, targets) = (looking(), two());
        ask(&Engine::new(root(), &targets, &fake, effects));
        let askers = fake.askers.take();
        assert!(askers.iter().any(|(plugin, _)| plugin == "outer"));
        askers
    };
    let form = |engine: &Engine<'_>| {
        engine.form("app", None, None, &mut |_| {}).unwrap();
    };
    let prepare = |engine: &Engine<'_>| {
        engine.prepare("app", &program()).unwrap();
    };
    for ask in [&form as &dyn Fn(&Engine<'_>), &prepare, &|engine| {
        states(engine, false);
    }] {
        assert!(askers(false, ask).iter().all(|(_, asked)| !asked));
    }
    // A run, also for what it shows of its command.
    assert!(askers(true, &prepare).iter().all(|(_, asked)| *asked));
}

#[test]
fn the_way_to_a_probe_does_not_count_against_it() {
    let limit = |targets: &[Target], timeout_ms: u64| {
        let mut fake = looking();
        for probe in fake.probes.values_mut().flatten() {
            probe.timeout_ms = timeout_ms;
        }
        let engine = Engine::new(root(), targets, &fake, false);
        engine.form("app", None, None, &mut |_| {}).unwrap();
        fake.limits.take()[0]
    };
    let own = Duration::from_secs(10);
    let here = [target("app", "inner", "")];
    assert_eq!(limit(&here, 10_000), own);
    assert_eq!(limit(&two(), 10_000), own + LONGEST_STEP);
    let mut far = two();
    far[1].saved.settings.insert("through".into(), "far".into());
    far.push(target("far", "outer", ""));
    assert_eq!(limit(&far, 10_000), own + 2 * LONGEST_STEP);
    // What a plugin asks for stays bounded.
    assert_eq!(limit(&two(), u64::MAX), LONGEST + LONGEST_STEP);
}

#[test]
fn a_value_of_this_computer_from_the_projects_file_waits_for_the_person() {
    let mut targets = two();
    let settings = &mut targets[1].saved.settings;
    settings.insert("host".into(), "chosen.example".into());
    let not_accepted = t!("targets.error.not_accepted", fields = "host");
    for effects in [false, true] {
        let fake = looking();
        let engine = Engine::new(root(), &targets, &fake, effects);
        for id in ["app", "build"] {
            let failed = message(engine.prepare(id, &program()));
            assert_eq!(failed, format!("BUILD: {not_accepted}"));
        }
        assert!(
            matches!(&states(&engine, effects)[1], StepState::Failed(failure)
            if failure.to_string().contains(&*not_accepted))
        );
        // The settings are still described, without the value and without a look at the place.
        let (_, broken) = engine.form("app", None, None, &mut |_| {}).unwrap();
        assert!(broken.is_some());
        engine.form("build", None, None, &mut |_| {}).unwrap();
        assert_eq!(*fake.ran.borrow(), Vec::<String>::new());
        let hosts = fake.hosts.borrow();
        assert_eq!(*hosts, [("outer".to_owned(), String::new())], "{effects}");
    }

    // What the person has on this computer counts, whatever the project says.
    let own = BTreeMap::from([("host".into(), "own.example".into())]);
    targets[1].local.values = own;
    let fake = looking();
    let engine = Engine::new(root(), &targets, &fake, true);
    engine.prepare("app", &program()).unwrap();
    let hosts = fake.hosts.borrow();
    let mut outer = hosts.iter().filter(|(plugin, _)| plugin == "outer");
    assert!(outer.clone().count() > 0 && outer.all(|(_, host)| host == "own.example"));
}

#[test]
fn only_what_the_editor_shows_is_a_preview() {
    let (fake, targets) = (looking(), two());
    let engine = Engine::new(root(), &targets, &fake, false);
    let ready = engine.prepare("app", &program()).unwrap();
    assert!(ready.stops.0.is_empty(), "it is never run");
    let asked = |plugin: &str, program: &str| -> Vec<bool> {
        let previews = fake.previews.borrow();
        let asked = previews
            .iter()
            .filter(|(p, q, _)| p == plugin && q == program);
        asked.map(|(.., preview)| *preview).collect()
    };
    assert_eq!(
        asked("inner", "php"),
        [true, true],
        "before and after the probe"
    );
    assert_eq!(asked("outer", "docker"), [false], "a probe is really run");
    assert_eq!(
        asked("outer", "inner"),
        [true, true],
        "the command, and what is shown"
    );
    // The directory of the wrapped client is shown as well.
    let directories = fake.directories.borrow();
    let shown = directories.iter().rfind(|(program, _)| program == "inner");
    assert_eq!(shown.unwrap().1, Directory::Absolute("/in/build".into()));
}

#[test]
fn a_target_on_the_way_that_does_not_answer_is_the_one_at_fault() {
    let lost = Outcome::Exited {
        code: Some(255),
        stdout: String::new(),
        stderr: "closed by remote host".into(),
    };
    let targets = two();
    let refusing = Fake {
        unreachable: Some("outer".into()),
        ..looking()
    };
    let losing = Fake {
        loses: true,
        ends: vec![("docker ps", lost)],
        ..looking()
    };
    for host in [&refusing, &losing] {
        let engine = Engine::new(root(), &targets, host, true);
        assert_eq!(
            message(engine.prepare("app", &program())),
            "BUILD: No answer"
        );
        let (form, broken) = engine.form("app", None, None, &mut |_| {}).unwrap();
        assert_eq!(form.probes, []);
        assert_eq!(broken.unwrap().to_string(), "BUILD: No answer");
        let states = states(&engine, true);
        assert_eq!(states[0], StepState::Skipped);
        assert!(matches!(&states[1], StepState::Failed(_)), "{states:?}");
    }
}

#[test]
fn what_has_to_be_started_first_is_no_failure_of_the_target_behind_it() {
    let up = Probe {
        effect: true,
        ..Probe::new("up", Command::new("start"))
    };
    let mut fake = looking();
    fake.probes.insert("outer".into(), vec![up]);
    let targets = two();
    let engine = Engine::new(root(), &targets, &fake, false);
    let refused = message(engine.prepare("app", &program()));
    assert_eq!(refused, format!("BUILD: {}", t!("targets.error.effect")));
    let (_, waiting) = engine.form("app", None, None, &mut |_| {}).unwrap();
    assert_eq!(waiting, Some(Failure::Waiting("BUILD".into())));
    assert!(fake.ran.borrow().is_empty(), "nothing was started");
    // The person asks: it is started, and then the target behind it is looked at.
    let engine = Engine::new(root(), &targets, &fake, true);
    let ok = StepState::Ok(String::new());
    assert_eq!(states(&engine, true), [ok.clone(), ok]);
    assert_eq!(fake.ran.borrow()[0], "start");
}

#[test]
fn the_pairs_of_a_target_are_those_written_by_hand_and_those_its_plugin_finds_now() {
    let pair = |project: &str, target: &str, origin: &str| PathPair {
        project: project.into(),
        target: target.into(),
        origin: origin.into(),
    };
    let mut targets = two();
    // `/old` was saved on another computer.
    let own = [pair("web", "/web", ""), pair("lib", "/old", "found")];
    targets[0].saved.paths = own.to_vec();
    let mut host = Fake {
        found: vec![pair(".", "/found", "found"), pair("web", "/no", "found")],
        ..Fake::default()
    };
    let known = Engine::new(root(), &targets, &host, false).paths("app");
    assert_eq!(
        known.pairs,
        [pair("web", "/web", ""), pair(".", "/found", "found")]
    );
    // Where the target itself is, not the one that it runs through.
    assert_eq!(known.root.as_deref(), Some("/web"));

    // Nothing is started for it. When nobody can look, what was saved is the best there is.
    let mut start = Probe::new("start", Command::new("start"));
    start.effect = true;
    host.probes
        .insert(targets[0].saved.plugin.clone(), vec![start]);
    let known = Engine::new(root(), &targets, &host, false).paths("app");
    assert_eq!(known.pairs, own);
    assert!(host.ran.borrow().is_empty(), "nothing was started");
    let known = Engine::new(root(), &targets, &host, false).paths("none");
    assert_eq!(known, Known::default());
}
