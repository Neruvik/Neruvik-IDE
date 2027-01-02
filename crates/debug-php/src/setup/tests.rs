use super::*;
use neruvik_plugin_sdk::targets::ProbeResult;
use std::collections::BTreeMap;

/// A PHP with these lines in place of those of a container where all is right.
fn report(place: &[(&str, &str)], settings: &[(&str, &str)], target: Option<Inside>) -> Report {
    let around = [
        ("php", "8.3.6"),
        ("container", "1"),
        ("host", "1"),
        ("gateway", "172.18.0.1"),
        ("first", "php-fpm"),
        ("image", "1"),
        ("system", "debian"),
    ];
    let right = [
        ("xdebug", "3.4.0"),
        (MODE, "debug"),
        (START, "trigger"),
        (CLIENT_HOST, HOST),
        (CLIENT_PORT, "9003"),
        ("file", "/usr/local/etc/php/conf.d/zz-neruvik.ini"),
        ("writable", "1"),
    ];
    let said = |before: &[(&str, &str)], own: &[(&str, &str)]| {
        let mut all: BTreeMap<String, String> = BTreeMap::new();
        for (name, value) in before.iter().chain(own) {
            all.insert((*name).into(), (*value).into());
        }
        let lines = all
            .iter()
            .map(|(name, value)| format!("\n{MARK}{name}={value}"));
        Outcome::Exited {
            code: Some(0),
            stdout: format!("Warning: something{}", lines.collect::<String>()),
            stderr: String::new(),
        }
    };
    let idle = settings.contains(&("xdebug", "")) && settings.contains(&("idle", "1"));
    let loaded = if idle { "3.4.0" } else { "" };
    let results = [
        (PLACE, said(&around, place)),
        (SETTINGS, said(&right, settings)),
        (LOADED, said(&[], &[("xdebug", loaded)])),
    ];
    let request = SetupRequest {
        debugger: crate::DEBUGGER.into(),
        root: Some("/app".into()),
        os: Some(Os::Linux),
        target,
        asked: true,
        port: Some(9003),
        key: "neruvik-shop".into(),
        adapter: Vec::new(),
        results: results
            .map(|(id, outcome)| ProbeResult {
                id: id.into(),
                outcome,
            })
            .into(),
        locale: "en".into(),
    };
    let reply = setup(&request);
    assert!(reply.is_valid(), "{reply:?}");
    match reply {
        SetupReply::Report(report) => *report,
        SetupReply::Probes { .. } => panic!("it knows enough"),
    }
}

fn inside(settings: &[(&str, &str)]) -> Inside {
    let settings = settings
        .iter()
        .map(|(name, value)| ((*name).into(), (*value).into()));
    Inside {
        name: "app".into(),
        plugin: "neruvik.docker-compose".into(),
        kind: "compose".into(),
        settings: settings.collect(),
    }
}

fn levels(report: &Report) -> Vec<(&str, Level)> {
    let wrong = report
        .checks
        .iter()
        .filter(|check| check.level != Level::Right);
    wrong.map(|check| (&*check.name, check.level)).collect()
}

#[test]
fn all_is_right() {
    let report = report(&[], &[], Some(inside(&[])));
    assert_eq!(levels(&report), []);
    assert_eq!(report.checks.len(), 6);
    assert_eq!((report.change, report.steps), (None, None));
}

#[test]
fn the_lines_set_right_what_is_wrong() {
    let own = [(MODE, "develop"), (START, "1"), (CLIENT_HOST, "localhost")];
    let report = report(&[], &own, Some(inside(&[])));
    let wrong = [
        (MODE, Level::Wrong),
        (START, Level::Limited),
        (CLIENT_HOST, Level::Wrong),
    ];
    assert_eq!(levels(&report), wrong);
    let change = report.change.expect("it can be set");
    let lines = "; Written by Neruvik\nxdebug.mode = develop,debug\n\
        xdebug.start_with_request = trigger\nxdebug.client_host = host.docker.internal\n\
        xdebug.client_port = 9003\n";
    assert_eq!(change.text, lines);
    let write = change.write.expect("it can be written");
    assert_eq!(write.args[4..], [change.file, change.text]);
    assert_eq!(change.restart.expect("a server").args[1], "kill -USR2 1");
    assert_eq!(change.notices.len(), 1);
}

#[test]
fn the_host_is_this_computer_as_php_sees_it() {
    let host = |place: &[(&str, &str)], host: &str, target: Option<Inside>| {
        let report = report(place, &[(CLIENT_HOST, host)], target);
        let text = report.change.map(|change| change.text);
        let line = text.as_deref().and_then(|text| {
            let mut lines = text.lines();
            lines.find_map(|line| line.strip_prefix("xdebug.client_host = "))
        });
        line.map(str::to_owned)
    };
    let to = |host: &str| Some(host.to_owned());
    assert_eq!(host(&[], "localhost", None), None);
    assert_eq!(host(&[], "10.0.0.5", None), to("127.0.0.1"));
    let container = || Some(inside(&[]));
    assert_eq!(host(&[], "10.0.0.5", container()), None, "nobody can tell");
    assert_eq!(host(&[("host", "")], HOST, container()), to("172.18.0.1"));
    let wsl = [("container", ""), ("wsl", "1")];
    assert_eq!(host(&wsl, "127.0.0.1", container()), to("172.18.0.1"));
    let ssh = [("container", ""), ("client", "192.0.2.7")];
    assert_eq!(host(&ssh, "localhost", container()), to("192.0.2.7"));
}

#[test]
fn a_file_is_only_written_where_it_helps() {
    let wrong = (MODE, "off");
    // What the environment says wins over every file.
    let own = report(&[("mode", "off")], &[], Some(inside(&[])));
    assert_eq!(levels(&own), [(MODE, Level::Wrong)]);
    assert_eq!(own.change, None);
    let own = report(
        &[("config", "client_host=localhost")],
        &[],
        Some(inside(&[])),
    );
    assert_eq!((levels(&own).len(), own.change), (1, None));

    let written = |settings: &[(&str, &str)], target| {
        let change = report(&[], settings, target).change.expect("the lines");
        change.write.is_some()
    };
    assert!(written(&[wrong], Some(inside(&[]))));
    assert!(!written(&[wrong, ("writable", "")], Some(inside(&[]))));
    assert!(!written(&[wrong, ("file", "")], Some(inside(&[]))));
    // Each run has a container of its own.
    assert!(!written(&[wrong], Some(inside(&[("mode", "new")]))));
}

#[test]
fn a_trigger_with_a_value_needs_the_same_key() {
    let level = |value: &str| {
        let report = report(&[], &[(TRIGGER_VALUE, value)], Some(inside(&[])));
        report.checks.last().map(|check| check.level)
    };
    assert_eq!(level("secret"), Some(Level::Wrong));
    assert_eq!(level("secret, neruvik-shop"), Some(Level::Right));
}

#[test]
fn xdebug_is_turned_on_or_installed_where_php_is() {
    let idle = report(&[], &[("xdebug", ""), ("idle", "1")], None);
    let change = idle.change.expect("it can be turned on");
    assert!(change.text.contains("\nzend_extension = xdebug\n"));

    let steps = |place: &[(&str, &str)], target| {
        let report = report(place, &[("xdebug", "")], target);
        assert_eq!(report.missing, "No Xdebug");
        let steps = report.steps.expect("what to do").steps;
        (
            steps[0].code.clone(),
            steps[0].command.clone(),
            steps[1].command.clone(),
        )
    };
    let compose = |settings: &[(&str, &str)]| Some(inside(settings));
    let (code, _, build) = steps(
        &[],
        compose(&[("service", "app"), ("files", "a.yml, b.yml")]),
    );
    assert_eq!(
        code,
        "RUN pecl install xdebug \\\n  && docker-php-ext-enable xdebug"
    );
    assert_eq!(build, "docker compose -f a.yml -f b.yml up -d --build app");
    let (.., build) = steps(&[], compose(&[("service", "app; rm x")]));
    assert_eq!(build, "", "it would mean something to the shell");
    let (code, ..) = steps(&[("system", "alpine"), ("image", "")], compose(&[]));
    assert_eq!(code, "RUN apk add --no-cache php83-pecl-xdebug");
    let (_, command, _) = steps(&[("image", ""), ("system", "ubuntu debian")], None);
    assert_eq!(command, "sudo apt-get install php8.3-xdebug");
}

/// What the editor does with the commands of the plugin, with more settings in a directory.
fn run(command: &Command, directory: &std::path::Path) -> Outcome {
    let mut php = std::process::Command::new(&command.program);
    php.args(&command.args)
        .env_remove("XDEBUG_MODE")
        .env("PHP_INI_SCAN_DIR", format!(":{}", directory.display()));
    for (name, value) in &command.variables {
        if let neruvik_plugin_sdk::targets::Value::Text(value) = value {
            php.env(name, value);
        }
    }
    let output = php.output().expect("PHP");
    Outcome::Exited {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[test]
#[ignore = "needs PHP with Xdebug 3"]
fn real_php_is_set_right_by_the_file() {
    let directory = tempfile::tempdir().expect("a directory");
    let wrong = "xdebug.mode = develop\nxdebug.start_with_request = yes\n";
    std::fs::write(directory.path().join("xdebug.ini"), wrong).expect("a file");
    let ask = || {
        let mut request = SetupRequest {
            debugger: crate::DEBUGGER.into(),
            root: None,
            os: Some(Os::Linux),
            target: None,
            asked: true,
            port: Some(9010),
            key: "neruvik-shop".into(),
            adapter: Vec::new(),
            results: Vec::new(),
            locale: "en".into(),
        };
        loop {
            match setup(&request) {
                SetupReply::Report(report) => return *report,
                SetupReply::Probes { probes } => {
                    let results = probes.into_iter().map(|probe| ProbeResult {
                        outcome: run(&probe.command, directory.path()),
                        id: probe.id,
                    });
                    request.results.extend(results);
                }
            }
        }
    };
    let report = ask();
    let wrong = [
        (MODE, Level::Wrong),
        (START, Level::Limited),
        (CLIENT_PORT, Level::Wrong),
    ];
    assert_eq!(levels(&report), wrong, "{report:?}");
    let change = report.change.expect("it can be set");
    let write = change.write.expect("it can be written");
    let Outcome::Exited { code, stderr, .. } = run(&write, directory.path()) else {
        panic!("it runs")
    };
    assert_eq!(code, Some(0), "{stderr}");
    let text = std::fs::read_to_string(&change.file).expect("the file");
    assert_eq!(text, change.text);
    let report = ask();
    assert_eq!(levels(&report), [], "{report:?}");
    assert_eq!(report.change, None);
}
