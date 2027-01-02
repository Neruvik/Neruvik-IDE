//! Runs what the plugin answers with against a real server:
//!
//! `NERUVIK_TEST_SSH="host other-host" cargo test -p neruvik-ssh --test server -- --ignored`
//!
//! Each host is a Linux system that the `ssh` of this computer logs in to without a question, with
//! the settings of the person who runs the tests. Users with different login shells are worth
//! testing. A name from `~/.ssh/config` also has to lead where the form says.
//! `NERUVIK_TEST_SSH_PASSWORD="host password"` adds a login with a password.

use neruvik_plugin_sdk::targets::{
    Check, CheckRequest, Command, CommandReply, CommandRequest, Directory, FormRequest, Launch,
    Outcome, Probe, ProbeResult, Provider, Target, Value,
};
use neruvik_ssh::client::{HOST, LOGIN, PASSWORD};
use neruvik_ssh::target::{KIND, Ssh};
use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Child, Command as Local, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn hosts() -> Vec<String> {
    let hosts = std::env::var("NERUVIK_TEST_SSH").expect("NERUVIK_TEST_SSH has the hosts");
    hosts.split_whitespace().map(str::to_owned).collect()
}

fn plugin() -> Ssh {
    Ssh::new(env!("CARGO_BIN_EXE_neruvik-ssh"))
}

fn start(command: &Command, password: &str) -> Child {
    let mut local = Local::new(&command.program);
    local.args(&command.args);
    for (name, value) in &command.variables {
        match value {
            Value::Text(text) => local.env(name, text),
            Value::Secret(_) => local.env(name, password),
        };
    }
    local.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = local.stderr(Stdio::piped()).spawn().expect("ssh");
    let mut pipe = child.stdin.take().expect("its input");
    let input = command.input.clone();
    thread::spawn(move || pipe.write_all(input.as_bytes()));
    child
}

fn output(command: &Command, password: &str) -> Output {
    let child = start(command, password);
    child.wait_with_output().expect("its output")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Runs the probes until there is an answer.
fn settle<T>(
    target: &mut Target,
    password: &str,
    mut ask: impl FnMut(&Target) -> Result<T, Vec<Probe>>,
) -> T {
    for _ in 0..8 {
        let probes = match ask(target) {
            Ok(done) => return done,
            Err(probes) => probes,
        };
        for probe in probes {
            let output = output(&probe.command, password);
            let outcome = Outcome::Exited {
                code: output.status.code(),
                stdout: text(&output.stdout),
                stderr: text(&output.stderr),
            };
            target.results.push(ProbeResult {
                id: probe.id,
                outcome,
            });
        }
    }
    panic!("it keeps asking")
}

fn target(host: &str) -> Target {
    Target {
        kind: KIND.into(),
        settings: BTreeMap::from([(HOST.into(), host.into())]),
        locale: "en".into(),
        ..Target::default()
    }
}

fn check(mut target: Target, password: &str) -> Result<String, String> {
    settle(&mut target, password, |target| {
        let target = target.clone();
        match plugin().check(&CheckRequest {
            target,
            asked: false,
        }) {
            Check::Probes { probes } => Err(probes),
            Check::Ok { detail } => Ok(Ok(detail)),
            Check::Failed { message, .. } => Ok(Err(message)),
        }
    })
}

fn launch(host: &str, run: &str, program: &[&str], variables: &[(&str, &str)]) -> Launch {
    launch_in(target(host), "", run, program, variables)
}

fn launch_in(
    mut target: Target,
    password: &str,
    run: &str,
    program: &[&str],
    variables: &[(&str, &str)],
) -> Launch {
    let owned = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
    let request = |target: &Target| CommandRequest {
        target: target.clone(),
        run: run.into(),
        program: program[0].into(),
        args: program[1..].iter().map(|&arg| arg.to_owned()).collect(),
        directory: Directory::Absolute("/".into()),
        variables: variables.iter().map(owned).collect(),
        paths: Vec::new(),
        preview: false,
        asked: true,
    };
    settle(&mut target, password, |target| {
        match plugin().command(&request(target)) {
            CommandReply::Probes { probes } => Err(probes),
            CommandReply::Launch(launch) => Ok(launch),
            CommandReply::Failed { message } => panic!("{message}"),
        }
    })
}

/// How many processes on the host have this command line.
fn count(host: &str, wanted: &str) -> usize {
    let script = "for d in /proc/[0-9]*; do tr '\\0' ' ' <$d/cmdline 2>/dev/null; echo; done";
    let launch = launch(host, "c0", &["sh", "-c", script], &[]);
    let output = text(&output(&launch.command, "").stdout);
    output.lines().filter(|line| line.trim() == wanted).count()
}

#[test]
#[ignore = "needs hosts"]
fn a_host_from_the_settings_is_reached_where_the_form_says() {
    let home = std::env::home_dir().expect("a home directory");
    let listed = neruvik_ssh::hosts::read(&home);
    for host in hosts() {
        if !listed.iter().any(|entry| entry.name == host) {
            continue;
        }
        let mut target = target(&host);
        target.place.home = Some(home.to_string_lossy().into_owned());
        let request = |target: &Target| FormRequest {
            target: target.clone(),
            changed: None,
            action: None,
        };
        let form = settle(&mut target, "", |target| {
            let form = plugin().form(&request(target)).expect("a form");
            if form.probes.is_empty() {
                Ok(form)
            } else {
                Err(form.probes)
            }
        });
        let view = form.view.expect("a view");
        let control = view.controls().find(|control| control.id == HOST);
        let note = &control.and_then(|one| one.field()).expect(HOST).description;

        // The server says which address the connection came to, and for whom.
        let script = "echo $SSH_CONNECTION; id -un";
        let run = launch(&host, "4a", &["sh", "-c", script], &[]);
        let printed = text(&output(&run.command, "").stdout);
        let mut words = printed.split_whitespace().skip(2);
        let (address, port, user) = (words.next(), words.next(), words.next());
        let asked = Local::new("ssh").args(["-G", &host]).output().expect("ssh");
        let asked = neruvik_ssh::client::Host::read(&text(&asked.stdout));
        assert!(note.contains(&asked.name), "{note}");
        assert_eq!(port, Some(&*asked.port), "{address:?}");
        assert_eq!(user, Some(&*asked.user));
    }
}

#[test]
#[ignore = "needs an SSH server"]
fn arguments_and_variables_arrive_as_they_are() {
    let texts = [
        "",
        "a b",
        "it's",
        "$HOME `id`",
        r"App\Test\'",
        r"end\",
        "two\nlines\n",
        "-n",
        "=ls",
        "~",
        "*",
        "%self",
        "grüße 🦀",
        "{a,b}",
        "!!",
    ];
    for host in hosts() {
        let words: Vec<&str> = ["printf", "%s\\0"].into_iter().chain(texts).collect();
        let printed = output(&launch(&host, "a1", &words, &[]).command, "");
        assert_eq!(
            text(&printed.stdout),
            format!("{}\0", texts.join("\0")),
            "{host}"
        );
        let names: Vec<String> = (0..texts.len())
            .map(|at| format!("NERUVIK_V{at}"))
            .collect();
        let pairs: Vec<_> = names.iter().map(String::as_str).zip(texts).collect();
        let printed = output(&launch(&host, "a2", &["env", "-0"], &pairs).command, "");
        let printed = text(&printed.stdout);
        for (name, value) in pairs {
            let pair = format!("{name}={value}");
            assert!(printed.split('\0').any(|own| own == pair), "{host}: {pair}");
        }
    }
}

#[test]
#[ignore = "needs an SSH server"]
fn a_failure_of_ssh_is_told_from_one_of_the_program() {
    for host in hosts() {
        let ended = |script: &str| {
            let launch = launch(&host, "e1", &["sh", "-c", script], &[]);
            let output = output(&launch.command, "");
            let (code, errors) = (output.status.code(), text(&output.stderr));
            let told = launch
                .exits
                .iter()
                .find(|exit| exit.explains(code, &errors));
            (code, told.map(|exit| exit.message.clone()))
        };
        assert_eq!(ended("exit 0"), (Some(0), None));
        assert_eq!(ended("echo Fatal >&2; exit 255"), (Some(255), None));
        assert_eq!(ended("kill -9 $$"), (Some(137), None));
        // The parent of the shell that sshd started is the process with the connection.
        let cut = "while read -r n v; do [ \"$n\" != PPid: ] || q=$v; done </proc/$PPID/status; \
                   kill -9 $q; sleep 1";
        let (code, message) = ended(cut);
        assert_eq!(code, Some(255));
        assert!(message.expect("a message").contains("was lost"));
    }
}

#[test]
#[ignore = "needs an SSH server"]
fn a_stop_leaves_nothing_whenever_it_comes() {
    for host in hosts() {
        for (index, delay) in [0, 40, 120, 250, 600].into_iter().enumerate() {
            // A time that nothing else sleeps for.
            let time = format!("7{}.{index}1", std::process::id());
            let script = format!(
                "trap '' HUP; sleep {time} & (setsid sleep {time} &); env -i sleep {time} & wait"
            );
            let run = format!("d{index}");
            let launch = launch(&host, &run, &["sh", "-c", &script], &[("A", "1")]);
            let mut child = start(&launch.command, "");
            thread::sleep(Duration::from_millis(delay));
            let began = Instant::now();
            let stopped = output(&launch.stop[0], "").status.success();
            assert!(began.elapsed() < Duration::from_secs(8), "{host}");
            let _ = child.kill();
            child.wait().expect("it ended");
            if !stopped {
                assert!(output(&launch.cleanup[0], "").status.success());
            }
            let left = count(&host, &format!("sleep {time}"));
            assert_eq!(left, 0, "{host} after {delay} ms");
        }
    }
}

#[test]
#[ignore = "needs an SSH server"]
fn a_wrong_password_ends_soon_and_the_right_one_opens() {
    let Ok(login) = std::env::var("NERUVIK_TEST_SSH_PASSWORD") else {
        return;
    };
    let (host, password) = login.split_once(' ').expect("a host and a password");
    let mut target = target(host);
    target.settings.insert(LOGIN.into(), PASSWORD.into());
    target.secrets.insert(PASSWORD.into());
    let opened = check(target.clone(), password);
    assert!(opened.expect("it opens").contains("logged in"));

    // The password stays here, and also opens the connection that stops a program.
    let printed = launch_in(
        target.clone(),
        password,
        "p1",
        &["env", "-0"],
        &[("A", "1")],
    );
    let printed = text(&output(&printed.command, password).stdout);
    assert!(printed.split('\0').any(|own| own == "A=1"), "{printed}");
    assert!(!printed.contains(password) && !printed.contains("NERUVIK_SSH"));
    let long = launch_in(target.clone(), password, "p2", &["sleep", "600"], &[]);
    let mut child = start(&long.command, password);
    assert!(output(&long.stop[0], password).status.success());
    assert!(!child.wait().expect("it ended").success());

    let began = Instant::now();
    let refused = check(target, "wrong").unwrap_err();
    assert!(refused.contains("refused the password"), "{refused}");
    assert!(began.elapsed() < Duration::from_secs(20));
}
