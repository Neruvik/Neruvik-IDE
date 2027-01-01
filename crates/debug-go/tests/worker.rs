//! Runs the plugin as the IDE does.

use neruvik_debug_go::{DEBUGGER, ID};
use neruvik_plugin_api::{VERSION, debuggers};
use neruvik_plugin_host::{BundledPlugin, Effect, Host, RequestOptions};
use neruvik_plugin_sdk::debuggers::{Debuggers, Start};
use neruvik_plugin_sdk::runtime::Identity;
use serde_json::json;
use std::fs;
use std::time::Duration;

const BASENAME: &str = "neruvik-debug-go";
const WORKER: &str = env!("CARGO_BIN_EXE_neruvik-debug-go");

#[test]
fn the_worker_names_its_files_and_what_it_needs() {
    let install = tempfile::tempdir().expect("a directory");
    let executable = format!("{BASENAME}{}", std::env::consts::EXE_SUFFIX);
    fs::copy(WORKER, install.path().join(&executable)).expect("the worker");
    let manifest = json!({
        "id": ID,
        "name": "Go debugger",
        "version": "0.1.0",
        "protocol_version": VERSION,
        "capabilities": [debuggers::CAPABILITY],
        "executable": executable,
    });
    let path = install.path().join(format!("{BASENAME}.json"));
    fs::write(path, manifest.to_string()).expect("the manifest");
    let identity = Identity {
        id: ID.into(),
        protocol_version: VERSION,
        capabilities: vec![debuggers::CAPABILITY.into()],
    };
    let plugin = BundledPlugin::new(BASENAME, identity);
    let mut host = Host::installed_bundled_at(plugin, install.path().to_path_buf());
    let client = host.client();
    let options = || RequestOptions {
        locale: "pl",
        timeout: Duration::from_secs(20),
        effect: Effect::ReadOnly,
    };
    let list: Debuggers = client
        .invoke(debuggers::LIST, &json!({"locale": "pl"}), options())
        .expect("a list");
    assert!(list.is_valid());
    assert_eq!(list.debuggers[0].files, ["go"]);
    let gone = json!({"status": "not_found"});
    let request = json!({
        "debugger": DEBUGGER, "file": "/shop/main.go", "root": "/shop", "scratch": "/tmp/one",
        "results": [{"id": "dlv", "outcome": gone}, {"id": "go-env", "outcome": gone}],
        "locale": "pl",
    });
    let start: Start = client
        .invoke(debuggers::START, &request, options())
        .expect("an answer");
    let Start::Failed { message } = start else {
        panic!("{start:?}")
    };
    assert!(message.contains("zainstaluj Delve"), "{message}");
    host.stop();
}
