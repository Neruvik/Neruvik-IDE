//! Runs the plugin as the IDE does.

use neruvik_docker::compose;
use neruvik_docker::container::{CONTAINER, ID, KIND};
use neruvik_plugin_api::{VERSION, targets};
use neruvik_plugin_host::{BundledPlugin, Client, Effect, Host, RequestOptions};
use neruvik_plugin_sdk::runtime::Identity;
use neruvik_plugin_sdk::targets::{CommandReply, Form, Kinds, KindsRequest};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::fs;
use std::time::Duration;

const BASENAME: &str = "neruvik-docker";
const COMPOSE: &str = "neruvik-docker-compose";

fn ask<T: DeserializeOwned>(client: &Client, method: &str, params: &impl Serialize) -> T {
    let options = RequestOptions {
        locale: "en",
        timeout: Duration::from_secs(20),
        effect: Effect::ReadOnly,
    };
    client.invoke(method, params, options).expect(method)
}

/// The plugin installed beside its manifest, as the IDE finds it.
fn started(
    basename: &'static str,
    id: &str,
    name: &str,
    worker: &str,
) -> (tempfile::TempDir, Host) {
    let install = tempfile::tempdir().expect("a directory");
    let executable = format!("{basename}{}", std::env::consts::EXE_SUFFIX);
    fs::copy(worker, install.path().join(&executable)).expect("the worker");
    let manifest = json!({
        "id": id,
        "name": name,
        "version": "0.1.0",
        "protocol_version": VERSION,
        "capabilities": [targets::CAPABILITY],
        "executable": executable,
    });
    let path = install.path().join(format!("{basename}.json"));
    fs::write(path, manifest.to_string()).expect("the manifest");
    let identity = Identity {
        id: id.into(),
        protocol_version: VERSION,
        capabilities: vec![targets::CAPABILITY.into()],
    };
    let plugin = BundledPlugin::new(basename, identity);
    let host = Host::installed_bundled_at(plugin, install.path().to_path_buf());
    (install, host)
}

#[test]
fn the_compose_worker_describes_its_kind_and_asks_before_it_answers() {
    let worker = env!("CARGO_BIN_EXE_neruvik-docker-compose");
    let (_install, mut host) = started(COMPOSE, compose::ID, "Docker Compose", worker);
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
    assert_eq!(
        (&*kind.id, &*kind.name, &*kind.badge),
        (compose::KIND, "Docker Compose", "DC")
    );
    let target = json!({
        "kind": compose::KIND,
        "settings": {compose::SERVICE: "app"},
        "place": {"root": "/shop"},
        "locale": "en",
    });
    let form: Form = ask(&client, targets::FORM, &target);
    assert!(form.is_valid() && !form.probes.is_empty());
    host.stop();
}

#[test]
fn the_worker_describes_its_kind_and_asks_before_it_answers() {
    let worker = env!("CARGO_BIN_EXE_neruvik-docker");
    let (_install, mut host) = started(BASENAME, ID, "Docker", worker);
    let client = host.client();

    let kinds = |locale: &str| {
        let request = KindsRequest {
            os: None,
            locale: locale.into(),
        };
        let kinds: Kinds = ask(&client, targets::KINDS, &request);
        assert!(kinds.is_valid());
        kinds
    };
    let polish = kinds("pl");
    let kinds = kinds("en");
    let [kind] = &kinds.kinds[..] else {
        panic!("one kind")
    };
    assert_eq!(
        (&*kind.id, &*kind.name, &*kind.badge),
        (KIND, "Docker", "D")
    );
    let description = "A running container or a new one from an image";
    assert_eq!(kind.description, description);
    assert_ne!(polish.kinds[0].description, description);

    let mut target = json!({
        "kind": KIND,
        "settings": {CONTAINER: "app"},
        "place": {"root": "/shop"},
        "locale": "en",
    });
    let form: Form = ask(&client, targets::FORM, &target);
    assert!(form.is_valid() && !form.probes.is_empty());
    let run = json!({
        "run": "5f0c", "program": "php", "args": [], "directory": {"project": "."},
        "variables": {}, "paths": [],
    });
    let fields = target.as_object_mut().expect("an object");
    fields.extend(run.as_object().expect("an object").clone());
    let reply: CommandReply = ask(&client, targets::COMMAND, &target);
    assert!(matches!(reply, CommandReply::Probes { .. }));
    host.stop();
}
