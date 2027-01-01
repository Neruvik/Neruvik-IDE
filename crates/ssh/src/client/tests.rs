use super::*;
use neruvik_plugin_sdk::targets::{Place, Value};

fn target(settings: &[(&str, &str)]) -> Target {
    let settings = settings
        .iter()
        .map(|(field, value)| ((*field).to_owned(), (*value).to_owned()));
    Target {
        settings: settings.collect(),
        place: Place {
            home: Some("/home/ada".into()),
            ..Place::default()
        },
        ..Target::default()
    }
}

/// What `ssh -G` of OpenSSH 10.6 writes, without most of its lines.
const KNOWN: &str = "host qa\r\nuser ada\nhostname 10.0.0.5\nport 2222\nproxyjump jump\n\
                     sendenv LANG\nsendenv LC_*\nglobalknownhostsfile /etc/ssh/ssh_known_hosts\n\
                     userknownhostsfile /home/ada/.ssh/known_hosts /home/ada/.ssh/known_hosts2\n";

#[test]
fn a_value_cannot_become_an_option_or_reach_a_shell() {
    for (field, value, fault) in [
        (HOST, "build.example.com", None),
        (HOST, "10.0.0.5", None),
        (HOST, "fe80::1%eth0", None),
        (HOST, "my_alias-2", None),
        (HOST, "", None),
        (HOST, "-oProxyCommand=id", Some(Wrong::Option)),
        (HOST, "a b", Some(Wrong::Character)),
        (HOST, "a;id", Some(Wrong::Character)),
        (HOST, "$(id)", Some(Wrong::Character)),
        (HOST, "a\nb", Some(Wrong::Character)),
        (HOST, "root@build", Some(Wrong::MoreThanHost)),
        (HOST, "ssh://build", Some(Wrong::MoreThanHost)),
        (HOST, "build:22", Some(Wrong::MoreThanHost)),
        (USER, "deploy", None),
        (USER, r"DOMAIN\ada", None),
        (USER, "ada@example.com", None),
        (USER, "-oProxyCommand=id", Some(Wrong::Option)),
        (USER, "a`id`", Some(Wrong::Character)),
        (USER, r"ada\", Some(Wrong::Character)),
        (PORT, "22", None),
        (PORT, "", None),
        (PORT, "0", Some(Wrong::Port)),
        (PORT, "+22", Some(Wrong::Port)),
        (PORT, "65536", Some(Wrong::Port)),
        (PORT, "-22", Some(Wrong::Option)),
        (KEY, "/home/ada/my keys/id", None),
        (KEY, "~/.ssh/id_%h", Some(Wrong::Pattern)),
        (KEY, "${HOME}/id", Some(Wrong::Pattern)),
    ] {
        assert_eq!(wrong(field, value), fault, "{field} {value}");
    }
}

#[test]
fn what_is_empty_is_left_to_the_settings_of_ssh() {
    let host = Host::read(KNOWN);
    let agent = target(&[(HOST, "build")]);
    let command = connect(&agent, &host, Purpose::Run, "/helper", "true".into());
    assert_eq!(
        command.args[command.args.len() - 3..],
        ["--", "build", "true"]
    );
    assert!(
        !command
            .args
            .iter()
            .any(|arg| arg == "-p" || arg == "-l" || arg == "-i")
    );
    let full = target(&[(HOST, "build"), (PORT, "2222"), (USER, "ada")]);
    let command = connect(&full, &host, Purpose::Run, "/helper", "true".into());
    let end = ["-p", "2222", "-l", "ada", "--", "build", "true"];
    assert_eq!(command.args[command.args.len() - 7..], end);
}

#[test]
fn no_connection_asks_accepts_a_key_or_stays_open() {
    let host = Host::read(KNOWN);
    let has = |command: &Command, option: &str| {
        let pair = ["-o", option];
        command.args.windows(2).any(|words| words == pair)
    };
    for (login, batch) in [(AGENT, "yes"), (KEY, "yes"), (PASSWORD, "no")] {
        let target = target(&[(HOST, "build"), (LOGIN, login), (KEY, "~/.ssh/id")]);
        for purpose in [Purpose::Check, Purpose::Run, Purpose::Stop] {
            let command = connect(&target, &host, purpose, "/helper", "true".into());
            for option in [
                "StrictHostKeyChecking=yes",
                "UpdateHostKeys=no",
                "ControlMaster=no",
                "ControlPath=none",
                "ServerAliveInterval=10",
                &format!("BatchMode={batch}"),
            ] {
                assert!(has(&command, option), "{login} {option}");
            }
            let forced = Value::Text("force".into());
            assert_eq!(command.variables["SSH_ASKPASS_REQUIRE"], forced);
            assert_eq!(
                command.variables["SSH_ASKPASS"],
                Value::Text("/helper".into())
            );
            // A program there keeps its language.
            let own = command.variables.contains_key("LC_ALL");
            assert_eq!(own, purpose == Purpose::Check);
            let secret = command.variables.get(askpass::PASSWORD);
            let expected = Value::Secret(PASSWORD.into());
            assert_eq!(secret, (login == PASSWORD).then_some(&expected));
            let key = command.args.iter().any(|arg| arg == "/home/ada/.ssh/id");
            assert_eq!(key, login == KEY);
        }
    }
    let password = target(&[(HOST, "build"), (LOGIN, PASSWORD)]);
    let command = connect(&password, &host, Purpose::Run, "/helper", "true".into());
    assert!(has(&command, "NumberOfPasswordPrompts=1"));
    let whose = Value::Text("ada@10.0.0.5".into());
    assert_eq!(command.variables[askpass::LOGIN], whose);
}

#[test]
fn trust_is_for_one_fingerprint_and_logs_in_nowhere() {
    let password = target(&[(HOST, "build"), (LOGIN, PASSWORD)]);
    let command = trust(&password, "/helper", "SHA256:abc");
    let line = command.args.join(" ");
    assert!(line.contains("StrictHostKeyChecking=ask") && !line.contains("Checking=yes"));
    assert!(line.contains("PreferredAuthentications=none"));
    assert!(!command.variables.contains_key(askpass::PASSWORD));
    let shown = Value::Text("SHA256:abc".into());
    assert_eq!(command.variables[askpass::FINGERPRINT], shown);
}

#[test]
fn the_password_is_not_sent_with_other_variables() {
    let sending = |patterns: &str| Host::read(&format!("user ada\n{patterns}")).gets_password();
    assert!(!Host::read(KNOWN).gets_password());
    assert!(!sending("sendenv LANG LC_* SSH_*\n"));
    for patterns in [
        "sendenv *\n",
        "sendenv LANG\nsendenv NERUVIK_*\n",
        "sendenv LC_* N*PASS?ORD\n",
    ] {
        assert!(sending(patterns), "{patterns}");
    }
}

#[test]
fn a_known_key_is_looked_for_as_ssh_keeps_it() {
    let args = |output: &str| {
        Host::read(output)
            .known_probe()
            .map(|probe| probe.command.args)
    };
    let file = "/home/ada/.ssh/known_hosts";
    let found = |name: &str| Some(["-F", name, "-f", file].map(str::to_owned).to_vec());
    assert_eq!(args(KNOWN), found("[10.0.0.5]:2222"));
    let usual = KNOWN.replace("2222", "22");
    assert_eq!(args(&usual), found("10.0.0.5"));
    assert_eq!(
        args(&format!("{usual}hostkeyalias build\n")),
        found("build")
    );
    assert_eq!(args(""), None);
}

#[test]
fn versions_that_ask_on_a_terminal_are_old() {
    for (version, old) in [
        ("OpenSSH_10.6p2, OpenSSL 4.1.1 1 Dec 2026", false),
        ("OpenSSH_8.4p1 Debian-5+deb11u3, OpenSSL 1.1.1w", false),
        ("OpenSSH_8.2p1 Ubuntu-4ubuntu0.13, OpenSSL 1.1.1f", true),
        ("OpenSSH_for_Windows_8.1p1, LibreSSL 3.0.2", true),
        ("OpenSSH_for_Windows_9.5p1, LibreSSL 3.8.2", false),
        ("something else", false),
    ] {
        assert_eq!(is_old(version), old, "{version}");
    }
}

#[test]
fn faults_of_a_key_file_are_told_apart() {
    for (errors, fault) in [
        (
            "Load key \"/k\": incorrect passphrase supplied to decrypt private key\r\n",
            KeyFault::Passphrase,
        ),
        ("/k: No such file or directory\r\n", KeyFault::Missing),
        (
            "Permissions 0644 for '/k' are too open.\r\nLoad key \"/k\": bad permissions\r\n",
            KeyFault::Open,
        ),
        ("Load key \"/k\": invalid format\r\n", KeyFault::Broken),
    ] {
        assert_eq!(key_fault(errors), fault);
    }
}

#[test]
fn the_shown_command_has_what_was_chosen() {
    let agent = target(&[(HOST, "build")]);
    assert_eq!(shown(&agent, "php -v".into()), ["ssh", "build", "php -v"]);
    let key = target(&[
        (HOST, "build"),
        (PORT, "2222"),
        (USER, "ada"),
        (LOGIN, KEY),
        (KEY, "~/.ssh/id"),
    ]);
    let words = [
        "ssh",
        "-i",
        "~/.ssh/id",
        "-p",
        "2222",
        "ada@build",
        "php -v",
    ];
    assert_eq!(shown(&key, "php -v".into()), words);
}

#[test]
fn only_keys_from_the_settings_count() {
    let keys = |names: &[&str]| {
        let lines: String = names
            .iter()
            .map(|name| format!("identityfile {name}\n"))
            .collect();
        Host::read(&lines).keys
    };
    assert_eq!(keys(&DEFAULT_KEYS), keys(&[]));
    // Versions differ in what they try.
    assert_eq!(keys(&DEFAULT_KEYS[..5]), keys(&[]));
    assert_eq!(keys(&["~/.ssh/id_rsa"]), ["~/.ssh/id_rsa"]);
    assert_eq!(keys(&["~/.ssh/id_rsa", "~/a"]), ["~/.ssh/id_rsa", "~/a"]);
}
