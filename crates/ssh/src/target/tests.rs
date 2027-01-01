use super::*;
use neruvik_plugin_sdk::targets::{ProbeResult, Value};
use std::collections::{BTreeMap, BTreeSet};

const VERSION: &str = "OpenSSH_10.6p2, OpenSSL 4.1.1 1 Dec 2026\n";
const KNOWN: &str = "user ada\nhostname 10.0.0.5\nport 22\n\
                     userknownhostsfile /home/ada/.ssh/known_hosts /home/ada/.ssh/known_hosts2\n";
const HASH: &str = "SHA256:WtJyx4CwSFaGLUw+12fqs0ncvOLu+05IAEvyjune/uc";

fn exited(code: i32, stdout: &str, stderr: &str) -> Outcome {
    Outcome::Exited {
        code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

fn reached(rest: &str) -> Outcome {
    let log = format!("debug1: Server host key: ssh-ed25519 {HASH}\r\n{rest}");
    exited(255, "", &log)
}

fn target(settings: &[(&str, &str)]) -> Target {
    let own = [(HOST, "build"), (DIRECTORY, "/srv/app")];
    let settings = own
        .iter()
        .chain(settings)
        .map(|(field, value)| ((*field).to_owned(), (*value).to_owned()));
    Target {
        kind: KIND.into(),
        settings: settings.collect(),
        locale: "en".into(),
        ..Target::default()
    }
}

fn with(mut target: Target, results: &[(&str, Outcome)]) -> Target {
    let own = [
        ("version", exited(0, "", VERSION)),
        ("host", exited(0, KNOWN, "")),
    ];
    for (id, outcome) in own.iter().chain(results) {
        target.results.retain(|result| result.id != *id);
        target.results.push(ProbeResult {
            id: (*id).into(),
            outcome: outcome.clone(),
        });
    }
    target
}

fn plugin() -> Ssh {
    Ssh::new("/opt/neruvik/neruvik-ssh")
}

fn check(target: Target) -> Check {
    let check = plugin().check(&CheckRequest {
        target,
        asked: false,
    });
    assert!(check.is_valid(), "{check:?}");
    check
}

fn failure(target: Target) -> (String, Option<Offer>) {
    match check(target) {
        Check::Failed { message, offer } => (message, offer),
        other => panic!("{other:?}"),
    }
}

fn command(target: Target) -> CommandRequest {
    CommandRequest {
        target,
        run: "5f0c".into(),
        program: "php".into(),
        args: vec!["-r".into(), "echo 'a';".into()],
        directory: Directory::Project(".".into()),
        variables: BTreeMap::from([("APP_KEY".into(), "s3cret".into())]),
        paths: Vec::new(),
        preview: false,
        asked: true,
    }
}

fn form(target: Target, action: Option<&str>) -> Form {
    let request = FormRequest {
        target,
        changed: None,
        action: action.map(str::to_owned),
    };
    let form = plugin().form(&request).expect("a form");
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

#[test]
fn nothing_is_asked_with_settings_that_cannot_be_used() {
    for (field, value) in [
        (HOST, ""),
        (HOST, "-oProxyCommand=id"),
        (USER, "-oProxyCommand=id"),
        (PORT, "x"),
        (DIRECTORY, "srv"),
    ] {
        let (message, offer) = failure(target(&[(field, value)]));
        assert!(!message.is_empty() && offer.is_none());
        assert_eq!(form(target(&[(field, value)]), None).probes, []);
        let reply = plugin().command(&command(target(&[(field, value)])));
        assert!(matches!(reply, CommandReply::Failed { .. }), "{field}");
    }
    let missing = [(LOGIN, KEY), (LOGIN, PASSWORD)];
    let messages = missing.map(|login| failure(target(&[login])).0);
    let expected = ["Choose the file of the private key.", "Enter the password."];
    assert_eq!(messages, expected);
}

#[test]
fn the_host_is_asked_only_after_ssh_itself() {
    let Check::Probes { probes } = check(target(&[])) else {
        panic!("probes")
    };
    let ids: Vec<_> = probes.iter().map(|probe| probe.id.as_str()).collect();
    assert_eq!(ids, ["version", "host"]);
    assert!(probes[1].command.args.contains(&"-G".to_owned()));
    let Check::Probes { probes } = check(with(target(&[]), &[])) else {
        panic!("a probe")
    };
    assert_eq!(probes.len(), 1);
    assert!(!probes[0].effect && probes[0].timeout_ms > 10_000);
    let ready = with(target(&[]), &[(READY, exited(0, "neruvik-ready\n", ""))]);
    let Check::Ok { detail } = check(ready) else {
        panic!("it is ready")
    };
    assert_eq!(detail, "ada is logged in to build");
}

#[test]
fn an_unknown_key_is_offered_with_its_fingerprint() {
    let unknown = "No ED25519 host key is known for build and you have requested strict checking.\
                   \r\nHost key verification failed.\r\n";
    let asked = with(target(&[]), &[(READY, reached(unknown))]);
    let (message, offer) = failure(asked.clone());
    assert!(message.contains(HASH), "{message}");
    let action = offer.expect("an offer").action;
    assert_eq!(hostkey::trusted(&action).as_deref(), Some(HASH));

    // The click stores the key with this fingerprint, once.
    let trusting = form(with(target(&[]), &[]), Some(&action));
    let [probe] = &trusting.probes[..] else {
        panic!("one probe")
    };
    assert!(probe.effect);
    let shown = Value::Text(HASH.into());
    let given = &probe.command.variables[crate::askpass::FINGERPRINT];
    assert_eq!(given, &shown);
    for (log, noted, wrong) in [
        (
            "Warning: Permanently added 'build' (ED25519) to the list of known hosts.\r\n",
            HASH,
            "",
        ),
        (
            "Host key verification failed.\r\n",
            "",
            "ssh: Host key verification failed.",
        ),
    ] {
        let answered = with(target(&[]), &[(TRUST, reached(log))]);
        let form = form(answered, Some(&action));
        assert_eq!(form.probes, []);
        let row = field(&form, FINGERPRINT);
        assert!(row.description.contains(noted), "{row:?}");
        assert_eq!(row.error, wrong);
    }
    let other = HASH.replace("Wt", "Xx");
    let log =
        format!("debug1: Server host key: ssh-ed25519 {other}\r\nHost key verification failed.");
    let answered = with(target(&[]), &[(TRUST, exited(255, "", &log))]);
    let row = field(&form(answered, Some(&action)), FINGERPRINT);
    assert!(row.error.starts_with("The host now has another key"));

    // A version that cannot be answered gets no offer that would not work.
    let old = exited(0, "", "OpenSSH_8.2p1 Ubuntu-4, OpenSSL 1.1.1f\n");
    let (message, offer) = failure(with(asked, &[("version", old)]));
    assert!(offer.is_none() && message.contains("terminal") && message.contains(HASH));
}

#[test]
fn a_changed_key_is_never_offered() {
    let changed = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
                   Offending ED25519 key in /home/ada/.ssh/known_hosts:3\r\n\
                   Host key verification failed.\r\n";
    let asked = with(target(&[]), &[(READY, reached(changed))]);
    let (message, offer) = failure(asked.clone());
    assert!(offer.is_none());
    assert!(message.contains("another key than before"), "{message}");
    assert!(message.contains("/home/ada/.ssh/known_hosts:3") && message.contains(HASH));
    let row = field(&form(asked, Some(FINGERPRINT)), FINGERPRINT);
    assert!(row.error.contains(HASH) && row.error.contains("another one is known"));
}

/// Settings, results of probes, and a part of the message.
type Case<'a> = (&'a [(&'a str, &'a str)], Vec<(&'a str, Outcome)>, &'a str);

#[test]
fn failures_are_told_apart() {
    let denied = |methods: &str| reached(&format!("ada@build: Permission denied ({methods}).\r\n"));
    let key = [(LOGIN, KEY), (KEY, "/k")];
    let refused = "ssh: connect to host 10.0.0.5 port 22: Connection refused\r\n";
    let no_name = "ssh: Could not resolve hostname jump: Name or service not known\r\n";
    let locked = "Load key \"/k\": incorrect passphrase supplied to decrypt private key\r\n";
    let cases: Vec<Case<'_>> = vec![
        (&[], vec![("host", Outcome::NotFound)], "is not installed"),
        (
            &[],
            vec![(
                "host",
                exited(255, "", "/c: line 1: Bad configuration option: x\r\n"),
            )],
            "ssh: /c: line 1: Bad configuration option: x",
        ),
        (
            &[],
            vec![(READY, Outcome::TimedOut)],
            "build does not answer",
        ),
        // The name of the person, and not the address behind it.
        (
            &[],
            vec![(READY, exited(255, "", refused))],
            "build refuses connections on port 22",
        ),
        (
            &[],
            vec![(READY, exited(255, "", no_name))],
            "no host with the name jump",
        ),
        (
            &[],
            vec![(READY, denied("publickey"))],
            "refused the login of ada",
        ),
        (
            &key,
            vec![
                (READY, denied("publickey")),
                ("key", exited(255, "", locked)),
            ],
            "has a passphrase",
        ),
        (
            &key,
            vec![
                (READY, denied("publickey")),
                ("key", exited(0, "ssh-ed25519 A\n", "")),
            ],
            "refused the key /k",
        ),
        (
            &[(LOGIN, PASSWORD)],
            vec![(READY, denied("publickey,password"))],
            "refused the password",
        ),
        (
            &[(LOGIN, PASSWORD)],
            vec![(READY, denied("publickey"))],
            "does not accept passwords",
        ),
        (
            &[(LOGIN, PASSWORD)],
            vec![("host", exited(0, "user ada\nsendenv *\n", ""))],
            "SendEnv",
        ),
        (
            &[(LOGIN, PASSWORD)],
            vec![(
                "version",
                exited(0, "", "OpenSSH_for_Windows_8.1p1, LibreSSL"),
            )],
            "OpenSSH 8.4",
        ),
        (
            &[],
            vec![(
                READY,
                exited(1, "This service allows sftp connections only.\n", ""),
            )],
            "sftp connections only",
        ),
        (
            &[],
            vec![(READY, exited(process::NO_DIRECTORY, "neruvik-ready\n", ""))],
            "no directory /srv/app on the host build",
        ),
        (
            &[],
            vec![(READY, exited(process::NO_PROC, "neruvik-ready\n", ""))],
            "no /proc",
        ),
    ];
    for (settings, results, expected) in cases {
        let mut asked = with(target(settings), &results);
        asked.secrets = BTreeSet::from([PASSWORD.to_owned()]);
        let (message, offer) = failure(asked);
        assert!(message.contains(expected), "{expected}: {message}");
        assert!(offer.is_none());
    }
    // The key is looked at only after the host refused it.
    let asked = with(target(&key), &[(READY, denied("publickey"))]);
    let Check::Probes { probes } = check(asked) else {
        panic!("a probe")
    };
    assert_eq!(probes[0].command.program, "ssh-keygen");
}

#[test]
fn a_run_has_its_variables_in_the_input_and_can_be_stopped() {
    let ready = with(target(&[]), &[(READY, exited(0, "neruvik-ready\n", ""))]);
    let reply = plugin().command(&command(ready));
    assert!(reply.is_valid());
    let CommandReply::Launch(launch) = reply else {
        panic!("{reply:?}")
    };
    assert!(launch.command.input.contains("s3cret"));
    let all = format!(
        "{:?} {:?} {:?}",
        launch.command.args, launch.stop, launch.cleanup
    );
    assert!(!all.contains("s3cret") && !launch.display.concat().contains("s3cret"));
    let shown = r"cd /srv/app && APP_KEY=… php -r 'echo '\''a'\'';'";
    assert_eq!(launch.display, ["ssh", "build", shown]);
    for end in launch.stop.iter().chain(&launch.cleanup) {
        assert!(end.args.last().is_some_and(|text| text.contains(" 5f0c ")));
        assert_eq!(end.input, "");
    }
    let explained = |error: &str| {
        let found = launch
            .exits
            .iter()
            .find(|exit| exit.explains(Some(255), error));
        found.map_or("", |exit| exit.message.as_str())
    };
    assert!(explained("Connection to 10.0.0.5 closed by remote host.").contains("was lost"));
    assert!(explained("ssh: connect to host 10.0.0.5 port 22: x").contains("not started"));
    assert_eq!(explained("PHP Fatal error:  Uncaught Error"), "");
}

#[test]
fn a_program_starts_in_its_directory_on_the_host() {
    let started = |directory: Directory, own: &str| {
        let ready = target(&[(DIRECTORY, own)]);
        let mut request = command(with(ready, &[]));
        // What the editor shows needs no answer of the host.
        request.preview = true;
        request.directory = directory;
        match plugin().command(&request) {
            CommandReply::Launch(launch) => Ok(launch.display[2].clone()),
            CommandReply::Failed { message } => Err(message),
            CommandReply::Probes { probes } => panic!("{probes:?}"),
        }
    };
    let project = |path: &str| Directory::Project(path.into());
    let starts = |directory, own: &str, start: &str| {
        let text = started(directory, own).expect("a command");
        assert!(text.starts_with(start), "{text}");
    };
    starts(project("web/css"), "/srv/app", "cd /srv/app/web/css && ");
    starts(Directory::Absolute("/x y".into()), "", "cd '/x y' && ");
    starts(Directory::Any, "/srv/app", "APP_KEY=… php");
    let message = started(project("."), "").unwrap_err();
    assert_eq!(message, "Enter the directory of the project on the host.");
    assert!(started(project("web"), "").unwrap_err().contains("web"));
}

#[test]
fn the_address_and_the_key_stay_on_this_computer() {
    let form = form(with(target(&[(LOGIN, KEY), (KEY, "/k")]), &[]), None);
    for field in [HOST, PORT, USER, LOGIN, KEY] {
        assert_eq!(form.store(field), Store::Computer, "{field}");
    }
    assert_eq!(form.store(DIRECTORY), Store::Project);
    let secret = super::tests::form(with(target(&[(LOGIN, PASSWORD)]), &[]), None);
    assert_eq!(secret.store(PASSWORD), Store::Secret);
    assert_eq!(form.paths[0].target, "/srv/app");
    assert_eq!(form.summary.step, "build");
}

#[test]
fn a_form_only_looks_into_known_hosts_until_it_is_asked_for_more() {
    let first = form(with(target(&[]), &[]), None);
    let [probe] = &first.probes[..] else {
        panic!("{:?}", first.probes)
    };
    assert_eq!(probe.command.program, "ssh-keygen");
    let known = with(target(&[]), &[("known", exited(0, "# Host found\n", ""))]);
    let row = field(&form(known, None), FINGERPRINT);
    assert_eq!(
        row.description,
        "Your known_hosts file has a key of this host."
    );
    let unknown = with(target(&[]), &[("known", exited(1, "", ""))]);
    let row = field(&form(unknown, None), FINGERPRINT);
    assert!(row.description.contains("never accepted"));
    let asked = form(with(target(&[]), &[]), Some(FINGERPRINT));
    assert_eq!(asked.probes[0].id, READY);
    let silent = with(target(&[]), &[(READY, Outcome::TimedOut)]);
    let row = field(&form(silent, Some(FINGERPRINT)), FINGERPRINT);
    assert_eq!(row.error, "The host build does not answer.");
}

#[test]
fn a_target_through_the_host_gets_the_directory_of_a_run_without_a_connection() {
    let place = |settings: &[(&str, &str)], pair: &str| {
        let pair = PathPair {
            project: ".".into(),
            target: pair.into(),
            ..PathPair::default()
        };
        plugin().place(&PlaceRequest {
            target: target(settings),
            paths: vec![pair],
            asked: true,
        })
    };
    let PlaceReply::Known(found) = place(&[], "/old") else {
        panic!("a place")
    };
    assert_eq!(found.root.as_deref(), Some("/srv/app"), "as a run");
    assert_eq!(found.os, Some(Os::Linux));
    assert_eq!(found.at.as_deref(), Some("on another computer"));
    let PlaceReply::Known(found) = place(&[(DIRECTORY, "")], "/old") else {
        panic!("a place")
    };
    assert_eq!(found.root.as_deref(), Some("/old"));
    let refused = place(&[(DIRECTORY, "app")], "/old");
    assert!(matches!(refused, PlaceReply::Failed { .. }), "{refused:?}");
}

/// A home directory with settings of SSH, and a target of the computer that has it.
fn at_home(config: &str, settings: &[(&str, &str)]) -> (tempfile::TempDir, Target) {
    let home = tempfile::tempdir().expect("a home directory");
    std::fs::create_dir(home.path().join(".ssh")).expect("its directory");
    std::fs::write(home.path().join(".ssh/config"), config).expect("its settings");
    let mut target = target(settings);
    target.place.home = Some(home.path().to_string_lossy().into_owned());
    (home, target)
}

#[test]
fn a_host_is_chosen_from_the_settings_of_ssh() {
    let config = "Host build\n  HostName build.example.com\nHost plain\nHost *.corp\n";
    let (_home, other) = at_home(config, &[(HOST, "elsewhere")]);
    let host = field(&form(other, None), HOST);
    let ui::Input::Select {
        options, editable, ..
    } = &host.input
    else {
        panic!("{host:?}");
    };
    assert!(editable, "an address can still be typed");
    let options: Vec<_> = options
        .iter()
        .map(|one| (&*one.value, &*one.label))
        .collect();
    let expected = [("build", "build · build.example.com"), ("plain", "")];
    assert_eq!(options, expected);
    assert!(host.description.starts_with("A name from ~/.ssh/config"));
}

#[test]
fn a_chosen_host_shows_what_the_settings_say() {
    let config = "Host build\n  HostName build.example.com\n";
    let (_home, chosen) = at_home(config, &[]);
    let early = field(&form(chosen.clone(), None), HOST);
    assert_eq!(early.description, "build.example.com, from ~/.ssh/config");

    let known = "user deploy\nhostname 10.0.0.7\nport 2222\nproxyjump bastion\n\
                 identityfile ~/.ssh/id_build\n";
    let shown = form(with(chosen, &[("host", exited(0, known, ""))]), None);
    let note = field(&shown, HOST).description;
    assert_eq!(note, "10.0.0.7 through bastion, from ~/.ssh/config");
    let hint = |id: &str| match field(&shown, id).input {
        ui::Input::Text { hint, .. } => hint,
        other => panic!("{other:?}"),
    };
    assert_eq!((&*hint(PORT), &*hint(USER)), ("2222", "deploy"));
    let note = field(&shown, LOGIN).description;
    assert_eq!(note, "Key from ~/.ssh/config: ~/.ssh/id_build");

    // The keys of the file are not those of the other ways to log in.
    let (_home, own) = at_home(config, &[(LOGIN, KEY), (KEY, "~/.ssh/other")]);
    let shown = form(with(own, &[("host", exited(0, known, ""))]), None);
    assert_eq!(field(&shown, LOGIN).description, "");
}
