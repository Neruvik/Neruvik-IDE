//! Runs the plugin as the IDE does, and its helper as `ssh` does.

use neruvik_plugin_api::{VERSION, targets};
use neruvik_plugin_host::{BundledPlugin, Client, Effect, Host, RequestOptions};
use neruvik_plugin_sdk::runtime::Identity;
use neruvik_plugin_sdk::targets::{Command, CommandReply, Form, Kinds, KindsRequest, Probe, Value};
use neruvik_ssh::target::{ID, KIND};
use neruvik_ssh::{askpass, client};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::process::Command as Local;
use std::time::Duration;

const BASENAME: &str = "neruvik-ssh";
const WORKER: &str = env!("CARGO_BIN_EXE_neruvik-ssh");

fn ask<T: DeserializeOwned>(client: &Client, method: &str, params: &impl Serialize) -> T {
    let options = RequestOptions {
        locale: "en",
        timeout: Duration::from_secs(20),
        effect: Effect::ReadOnly,
    };
    client.invoke(method, params, options).expect(method)
}

#[test]
fn the_worker_describes_its_kind_and_names_itself_as_the_helper() {
    let install = tempfile::tempdir().expect("a directory");
    let executable = format!("{BASENAME}{}", std::env::consts::EXE_SUFFIX);
    fs::copy(WORKER, install.path().join(&executable)).expect("the worker");
    let manifest = json!({
        "id": ID,
        "name": "SSH",
        "version": "0.1.0",
        "protocol_version": VERSION,
        "capabilities": [targets::CAPABILITY],
        "executable": executable,
    });
    let path = install.path().join(format!("{BASENAME}.json"));
    fs::write(path, manifest.to_string()).expect("the manifest");
    let identity = Identity {
        id: ID.into(),
        protocol_version: VERSION,
        capabilities: vec![targets::CAPABILITY.into()],
    };
    let plugin = BundledPlugin::new(BASENAME, identity);
    let mut host = Host::installed_bundled_at(plugin, install.path().to_path_buf());
    let client = host.client();

    let request = KindsRequest {
        os: None,
        locale: "pl".into(),
    };
    let kinds: Kinds = ask(&client, targets::KINDS, &request);
    assert!(kinds.is_valid());
    let [kind] = &kinds.kinds[..] else {
        panic!("one kind")
    };
    assert_eq!((&*kind.id, &*kind.name, &*kind.badge), (KIND, "SSH", "S"));
    assert_eq!(kind.description, "Polecenia na innym komputerze");
    assert_eq!(kind.through_field, None);

    let version = json!({"status": "exited", "code": 0, "stdout": "", "stderr": "OpenSSH_10.6"});
    let known = json!({"status": "exited", "code": 0, "stdout": "user ada\n", "stderr": ""});
    let results = json!([{"id": "version", "outcome": version}, {"id": "host", "outcome": known}]);
    let mut target = json!({
        "kind": KIND,
        "settings": {client::HOST: "build", "directory": "/srv/app"},
        "place": {"root": "/shop"},
        "locale": "en",
        "results": results,
    });
    let form: Form = ask(&client, targets::FORM, &target);
    assert!(form.is_valid());
    let run = json!({
        "run": "5f0c", "program": "php", "args": [], "directory": {"project": "."},
        "variables": {}, "paths": [],
    });
    let fields = target.as_object_mut().expect("an object");
    fields.extend(run.as_object().expect("an object").clone());
    let reply: CommandReply = ask(&client, targets::COMMAND, &target);
    let CommandReply::Probes { probes } = reply else {
        panic!("{reply:?}")
    };
    let [Probe { command, .. }] = &probes[..] else {
        panic!("one probe")
    };
    let Value::Text(helper) = &command.variables["SSH_ASKPASS"] else {
        panic!("a path")
    };
    let helper = Path::new(helper);
    let name = format!("{BASENAME}{}", std::env::consts::EXE_SUFFIX);
    assert!(helper.is_file() && helper.ends_with(name), "{helper:?}");
    host.stop();
}

/// What the helper answers in the environment of a command, with its exit code.
fn helped(command: &Command, question: &str) -> (String, bool) {
    let mut local = Local::new(WORKER);
    for (name, value) in &command.variables {
        match value {
            Value::Text(text) => local.env(name, text),
            Value::Secret(_) => local.env(name, "pass \"word\" $1"),
        };
    }
    let output = local.arg(question).output().expect("the helper");
    let answer = String::from_utf8_lossy(&output.stdout).into_owned();
    (answer, output.status.success())
}

#[test]
fn the_helper_answers_for_the_host_of_the_target_only() {
    let command = Command::new("ssh")
        .variable(askpass::ASKED, "1")
        .variable(askpass::LOGIN, "ada@build")
        .secret(askpass::PASSWORD, "password");
    let (answer, ended) = helped(&command, "ada@build's password: ");
    assert_eq!((answer.trim_end(), ended), ("pass \"word\" $1", true));
    let refused = (String::new(), false);
    assert_eq!(helped(&command, "ada@jump's password: "), refused);
    let agent = Command::new("ssh").variable(askpass::ASKED, "1");
    for question in [
        "ada@build's password: ",
        "Enter passphrase for key '/home/ada/.ssh/id': ",
        "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
    ] {
        assert_eq!(helped(&agent, question), refused);
    }
}
