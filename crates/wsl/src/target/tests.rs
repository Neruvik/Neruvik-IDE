use super::*;
use neruvik_plugin_sdk::targets::{Place, ProbeResult, Value};
use std::collections::BTreeMap;

fn exited(code: i32, stdout: &str) -> Outcome {
    Outcome::Exited {
        code: Some(code),
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

const NAMES: &str = "Ubuntu-24.04\r\nDebian\r\ndocker-desktop\r\n";
const VERBOSE: &str = "  NAME STATE VERSION\r\n* Ubuntu-24.04 Running 2\r\n  Debian Stopped 2\r\n";

fn target(settings: &[(&str, &str)]) -> Target {
    let owned = |(field, value): &(&str, &str)| ((*field).to_owned(), (*value).to_owned());
    Target {
        kind: KIND.into(),
        settings: settings.iter().map(owned).collect(),
        place: Place {
            root: Some(r"C:\Projekty\Neruvik".into()),
            os: Some(Os::Windows),
            ..Place::default()
        },
        locale: "en".into(),
        ..Target::default()
    }
}

fn with(mut target: Target, results: &[(&str, Outcome)]) -> Target {
    for (id, outcome) in results {
        target.results.retain(|result| result.id != *id);
        target.results.push(ProbeResult {
            id: (*id).into(),
            outcome: outcome.clone(),
        });
    }
    target
}

fn listed(settings: &[(&str, &str)]) -> Target {
    with(
        target(settings),
        &[
            (distributions::NAMES, exited(0, NAMES)),
            (distributions::DEFAULT, exited(0, VERBOSE)),
            (distributions::RUNNING, exited(0, "Ubuntu-24.04\r\n")),
        ],
    )
}

fn form(target: Target) -> Form {
    let request = FormRequest {
        target,
        changed: None,
        action: None,
    };
    let form = Wsl.form(&request).expect("a form");
    assert!(form.is_valid(), "{form:?}");
    form
}

fn field(form: &Form, id: &str) -> ui::Field {
    let view = form.view.as_ref().expect("a view");
    let control = view.controls().find(|control| control.id == id);
    control
        .and_then(|control| control.field())
        .cloned()
        .expect(id)
}

fn options(field: &ui::Field) -> (Vec<(String, String)>, ui::Options) {
    let ui::Input::Select { options, state, .. } = &field.input else {
        panic!("a select")
    };
    let pairs = options
        .iter()
        .map(|option| (option.value.clone(), option.label.clone()));
    (pairs.collect(), state.clone())
}

fn check(target: Target, asked: bool) -> Check {
    let check = Wsl.check(&CheckRequest { target, asked });
    assert!(check.is_valid(), "{check:?}");
    check
}

fn failure(target: Target) -> String {
    match check(target, true) {
        Check::Failed { message, .. } => message,
        other => panic!("{other:?}"),
    }
}

fn command(target: Target) -> CommandRequest {
    CommandRequest {
        target,
        run: "5f0c".into(),
        program: "cargo".into(),
        args: vec!["test".into()],
        directory: Directory::Project(".".into()),
        variables: BTreeMap::from([("APP_ENV".into(), "test".into())]),
        paths: Vec::new(),
        preview: false,
        asked: true,
    }
}

fn reply(request: &CommandRequest) -> CommandReply {
    let reply = Wsl.command(request);
    assert!(reply.is_valid(), "{reply:?}");
    reply
}

fn launch(request: &CommandRequest) -> Launch {
    match reply(request) {
        CommandReply::Launch(launch) => launch,
        other => panic!("{other:?}"),
    }
}

fn probes_of(check: Check) -> Vec<Probe> {
    match check {
        Check::Probes { probes } => probes,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_kind_is_only_for_windows_and_nothing_runs_elsewhere() {
    let unavailable = |os| Wsl.kinds_on("pl", os)[0].unavailable.clone();
    assert_eq!(unavailable(Some(Os::Windows)), None);
    for os in [Os::Linux, Os::Macos] {
        assert_eq!(
            unavailable(Some(os)).as_deref(),
            Some("Tylko w systemie Windows")
        );
    }
    assert_eq!(unavailable(None).is_none(), cfg!(windows));
    for os in [None, Some(Os::Linux)] {
        let mut elsewhere = target(&[(DISTRIBUTION, "Ubuntu-24.04"), (USER, "ala")]);
        elsewhere.place.os = os;
        // The settings are all shown, and nothing is asked for.
        let form = form(elsewhere.clone());
        assert!(form.probes.is_empty() && form.paths.is_empty());
        let (options, _) = options(&field(&form, DISTRIBUTION));
        assert!(options.iter().any(|(value, _)| value == "Ubuntu-24.04"));
        field(&form, USER);
        field(&form, LOGIN);
        assert_eq!(failure(elsewhere.clone()), "Only on Windows");
        assert!(matches!(
            reply(&command(elsewhere)),
            CommandReply::Failed { .. }
        ));
    }
}

#[test]
fn opening_a_target_lists_and_starts_nothing() {
    let first = form(target(&[]));
    assert_eq!(
        options(&field(&first, DISTRIBUTION)).1,
        ui::Options::Loading
    );
    assert_eq!(first.probes, distributions::probes().to_vec());
    assert!(first.probes.iter().all(|probe| !probe.effect));
    let args: Vec<_> = first
        .probes
        .iter()
        .map(|probe| probe.command.args.join(" "))
        .collect();
    assert_eq!(
        args,
        [
            "--list --quiet",
            "--list --verbose",
            "--list --running --quiet"
        ]
    );

    // A running one is asked where it has the project.
    let done = form(listed(&[]));
    let [probe] = &done.probes[..] else {
        panic!("{:?}", done.probes)
    };
    assert_eq!(
        probe.command.args.join("|"),
        r"--distribution|Ubuntu-24.04|--exec|wslpath|-u|C:\Projekty\Neruvik"
    );
    let done = form(with(
        listed(&[]),
        &[(ROOT, exited(0, "/c/Projekty/Neruvik\n"))],
    ));
    assert_eq!(done.probes.len(), 0);
    assert_eq!(done.paths[0].target, "/c/Projekty/Neruvik");
    assert_eq!(done.paths[0].origin, "automatically");
    let (offered, _) = options(&field(&done, DISTRIBUTION));
    assert_eq!(
        offered[0],
        (String::new(), "Default (Ubuntu-24.04)".to_owned())
    );
    let names: Vec<_> = offered[1..]
        .iter()
        .map(|(value, _)| value.as_str())
        .collect();
    assert_eq!(names, ["Ubuntu-24.04", "Debian"]);
    assert_eq!(
        done.stores,
        BTreeMap::from([(USER.to_owned(), Store::Computer)])
    );

    // A stopped one is left stopped.
    let stopped = form(listed(&[(DISTRIBUTION, "debian")]));
    assert_eq!(stopped.probes.len(), 0);
    let distribution = field(&stopped, DISTRIBUTION);
    assert!(
        distribution.description.starts_with("Stopped"),
        "{distribution:?}"
    );
    assert_eq!(stopped.paths[0].target, "/mnt/c/Projekty/Neruvik");
}

#[test]
fn a_check_of_the_editor_does_not_start_a_distribution() {
    let stopped = listed(&[(DISTRIBUTION, "Debian")]);
    let Check::Ok { detail } = check(stopped.clone(), false) else {
        panic!("not started")
    };
    assert!(detail.starts_with("Debian is stopped"), "{detail}");
    // The person's check does, with a probe that changes something.
    let [probe] = &probes_of(check(stopped.clone(), true))[..] else {
        panic!("one probe")
    };
    assert!(probe.effect && probe.id == START);
    let ready = exited(0, "neruvik-ready ala\n");
    let Check::Ok { detail } = check(with(stopped, &[(START, ready.clone())]), true) else {
        panic!("ready")
    };
    assert!(
        detail.contains("ala") && detail.contains("has been started"),
        "{detail}"
    );
    // A running one is looked into without starting anything.
    let [probe] = &probes_of(check(listed(&[]), false))[..] else {
        panic!("one probe")
    };
    assert!(!probe.effect && probe.id == READY);
    let Check::Ok { detail } = check(with(listed(&[]), &[(READY, ready)]), false) else {
        panic!("ready")
    };
    assert_eq!(detail, "Ready: ala in Ubuntu-24.04.");
}

#[test]
fn what_is_wrong_is_told_apart() {
    let none = exited(0, "");
    let missing = |id| with(target(&[]), &[(distributions::NAMES, id)]);
    let lists = |names: Outcome| {
        with(
            missing(names),
            &[
                (distributions::DEFAULT, none.clone()),
                (distributions::RUNNING, none.clone()),
            ],
        )
    };
    assert!(failure(lists(Outcome::NotFound)).contains("no wsl.exe"));
    let not_installed = exited(1, "The Windows Subsystem for Linux is not installed.\r\n");
    let message = failure(lists(not_installed));
    assert!(message.contains("wsl --install") && message.contains("not installed"));
    assert!(failure(lists(none.clone())).starts_with("No distribution is installed"));
    assert!(failure(listed(&[(DISTRIBUTION, "Fedora")])).contains("no distribution Fedora"));
    for (field, value) in [(DISTRIBUTION, "--system"), (USER, "-u"), (USER, "a\nb")] {
        let message = failure(listed(&[(field, value)]));
        assert!(message.starts_with("The value"), "{message}");
    }

    let answers = |code, said: &str| {
        let target = listed(&[(USER, "nobody2")]);
        failure(with(target, &[(READY, exited(code, said))]))
    };
    let message = answers(
        -1,
        "User not found.\r\nError code: Wsl/Service/CreateInstance/WSL_E_USER_NOT_FOUND\r\n",
    );
    assert_eq!(
        message,
        "The distribution Ubuntu-24.04 has no user nobody2."
    );
    let message = answers(-1, "Error code: Wsl/Service/WSL_E_DISTRO_NOT_FOUND\r\n");
    assert!(
        message.contains("no distribution Ubuntu-24.04"),
        "{message}"
    );
    let message = answers(launch::NO_DIRECTORY, "");
    assert!(message.contains(r"C:\Projekty\Neruvik"), "{message}");
    assert!(answers(launch::NO_PROC, "").contains("/proc"));
    assert!(answers(1, "Something else.").ends_with("Something else."));
    let timed_out = with(listed(&[]), &[(READY, Outcome::TimedOut)]);
    assert!(failure(timed_out).contains("did not start in time"));
}

#[test]
fn a_run_names_the_distribution_and_the_directory() {
    let ready = (READY, exited(0, "neruvik-ready ala\n"));
    let request = command(with(listed(&[(USER, "ala")]), std::slice::from_ref(&ready)));
    let launch = launch(&request);
    // The default one is named, so that a stop finds the same one.
    let start = ["--distribution", "Ubuntu-24.04", "--user", "ala", "--exec"];
    assert_eq!(launch.command.args[..5], start);
    for command in launch.stop.iter().chain(&launch.cleanup) {
        assert_eq!(command.args[..5], start);
        assert_eq!(command.args[5], "sh");
        assert_eq!(command.variables["WSL_UTF8"], Value::Text("1".into()));
    }
    assert!(
        launch
            .command
            .input
            .contains(r"wslpath -u 'C:'\\'Projekty'\\'Neruvik'")
    );
    assert!(launch.command.input.contains("export APP_ENV=test"));
    assert_eq!(
        launch.display.last().unwrap(),
        "cd /mnt/c/Projekty/Neruvik && APP_ENV=… cargo test"
    );
    let codes: Vec<_> = launch
        .exits
        .iter()
        .map(|exit| (exit.code, exit.client))
        .collect();
    assert_eq!(codes, [(-1, true), (126, false), (127, false)]);
}

#[test]
fn a_directory_of_the_project_is_translated_each_time() {
    let ready = (READY, exited(0, "neruvik-ready ala\n"));
    let mut request = command(with(listed(&[]), std::slice::from_ref(&ready)));
    request.directory = Directory::Project("crates/wsl".into());
    let pair = |target: &str, origin: &str| PathPair {
        project: ".".into(),
        target: target.into(),
        origin: origin.into(),
    };
    // A pair that the plugin found on another computer does not count.
    request.paths = vec![pair("/mnt/c/Users/someone/Neruvik", "automatically")];
    let input = launch(&request).command.input;
    assert!(
        input.contains(r"'Projekty'\\'Neruvik'\\'crates'\\'wsl'"),
        "{input}"
    );
    assert!(!input.contains("someone"));
    request.paths = vec![pair("/srv/neruvik", "")];
    assert!(
        launch(&request)
            .command
            .input
            .starts_with("cd -- /srv/neruvik/crates/wsl ")
    );

    request.paths.clear();
    request.directory = Directory::Absolute("/opt/x".into());
    assert!(launch(&request).command.input.starts_with("cd -- /opt/x "));
    // A command of another plugin that does not depend on it.
    request.directory = Directory::Any;
    assert!(
        launch(&request)
            .command
            .input
            .starts_with("set -- cargo test\n")
    );

    request.directory = Directory::Project(".".into());
    for (root, wanted) in [
        (r"\\server\share", "another computer"),
        (
            r"\\wsl$\Debian\home\ala",
            "distribution Debian, not in Ubuntu-24.04",
        ),
    ] {
        request.target.place.root = Some(root.into());
        let CommandReply::Failed { message } = reply(&request) else {
            panic!("{root}")
        };
        assert!(message.contains(wanted), "{message}");
        assert!(failure(request.target.clone()).contains(wanted));
        let form = form(request.target.clone());
        assert!(field(&form, DISTRIBUTION).error.contains(wanted));
        assert_eq!(form.paths.len(), 0);
    }
    request.target.place.root = Some(r"\\wsl.localhost\ubuntu-24.04\home\ala".into());
    assert!(
        launch(&request)
            .command
            .input
            .starts_with("cd -- /home/ala ")
    );
}

#[test]
fn what_the_editor_shows_and_a_stopped_distribution() {
    // The editor only shows the command.
    let mut preview = command(listed(&[(DISTRIBUTION, "Debian")]));
    preview.preview = true;
    launch(&preview);
    // A run starts a stopped distribution.
    preview.preview = false;
    let CommandReply::Probes { probes } = reply(&preview) else {
        panic!("probes")
    };
    assert!(probes[0].effect && probes[0].id == START);
    preview.target.settings.insert(LOGIN.into(), "false".into());
    let target = with(
        preview.target.clone(),
        &[(START, exited(0, "neruvik-ready ala\n"))],
    );
    preview.target = target;
    let command = launch(&preview).command;
    assert!(!command.args.iter().any(|arg| arg.contains("getent")));
}

fn place(target: Target, paths: Vec<PathPair>, asked: bool) -> PlaceReply {
    let request = PlaceRequest {
        target,
        paths,
        asked,
    };
    let reply = Wsl.place(&request);
    assert!(reply.is_valid(), "{reply:?}");
    reply
}

fn known(reply: PlaceReply) -> Place {
    match reply {
        PlaceReply::Known(place) => place,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_target_through_a_distribution_learns_where_it_has_the_project() {
    let probe = |reply: PlaceReply| match reply {
        PlaceReply::Probes { probes } => <[Probe; 1]>::try_from(probes).expect("one probe"),
        other => panic!("{other:?}"),
    };
    let pair = |origin: &str| {
        vec![PathPair {
            project: ".".into(),
            target: "/home/ada/app".into(),
            origin: origin.into(),
        }]
    };
    // As in a run, a pair that was found, maybe on another computer, does not count.
    let [asks] = probe(place(listed(&[]), pair("automatically"), false));
    assert_eq!(asks.id, ROOT);
    let mounted = with(listed(&[]), &[(ROOT, exited(0, "/windows/c/Neruvik\n"))]);
    let found = known(place(mounted, Vec::new(), true));
    assert_eq!(found.root.as_deref(), Some("/windows/c/Neruvik"));
    assert_eq!(
        (found.os, found.at.as_deref()),
        (Some(Os::Linux), Some("in WSL"))
    );
    let by_hand = known(place(listed(&[]), pair(""), true));
    assert_eq!(by_hand.root.as_deref(), Some("/home/ada/app"));

    // Only what the person asked for starts a distribution.
    let stopped = || listed(&[(DISTRIBUTION, "Debian")]);
    let guess = known(place(stopped(), Vec::new(), false));
    assert_eq!(guess.root.as_deref(), Some("/mnt/c/Projekty/Neruvik"));
    let [starts] = probe(place(stopped(), Vec::new(), true));
    assert!(starts.effect && starts.id == START);
    let started = with(stopped(), &[(START, exited(0, "neruvik-ready ada\n"))]);
    let [asks] = probe(place(started, Vec::new(), true));
    assert_eq!(asks.id, ROOT);

    let mut nowhere = listed(&[]);
    nowhere.place.root = None;
    assert_eq!(known(place(nowhere, Vec::new(), true)).root, None);
    let gone = place(listed(&[(DISTRIBUTION, "Arch")]), Vec::new(), true);
    assert!(matches!(gone, PlaceReply::Failed { .. }), "{gone:?}");
}
