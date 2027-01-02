//! Runs the plugin as the IDE does.

use neruvik_debug_php::{ADAPTER, DEBUGGER, ID};
use neruvik_plugin_api::{VERSION, debuggers};
use neruvik_plugin_host::{BundledPlugin, Effect, Host, RequestOptions};
use neruvik_plugin_sdk::debuggers::{Debuggers, Start, adapter};
use neruvik_plugin_sdk::runtime::Identity;
use serde_json::json;
use std::fs;
use std::io::BufReader;
use std::time::Duration;

const BASENAME: &str = "neruvik-debug-php";
const WORKER: &str = env!("CARGO_BIN_EXE_neruvik-debug-php");

#[test]
fn the_worker_is_a_plugin_and_an_adapter() {
    let install = tempfile::tempdir().expect("a directory");
    let executable = format!("{BASENAME}{}", std::env::consts::EXE_SUFFIX);
    fs::copy(WORKER, install.path().join(&executable)).expect("the worker");
    let manifest = json!({
        "id": ID,
        "name": "PHP debugger",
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
    assert_eq!(list.debuggers[0].files, ["php"]);
    let gone = json!({"status": "not_found"});
    let ids = ["php", "php-with-xdebug"];
    let request = json!({
        "debugger": DEBUGGER, "file": "/shop/index.php", "root": "/shop", "scratch": "/tmp/one",
        "results": ids.map(|id| json!({"id": id, "outcome": gone})),
        "locale": "pl",
    });
    let start: Start = client
        .invoke(debuggers::START, &request, options())
        .expect("an answer");
    let Start::Failed { message } = start else {
        panic!("{start:?}")
    };
    assert!(message.contains("PHP nie jest zainstalowane"), "{message}");
    host.stop();

    // The same program speaks to the editor as an adapter, until the editor goes.
    let mut child = std::process::Command::new(WORKER)
        .arg(ADAPTER)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("the adapter");
    let mut input = child.stdin.take().expect("its input");
    let mut output = BufReader::new(child.stdout.take().expect("its output"));
    let initialize = json!({"seq": 1, "type": "request", "command": "initialize",
        "arguments": {"locale": "pl"}});
    adapter::write(&mut input, &initialize).expect("it listens");
    let answer = adapter::read(&mut output).expect("an answer").expect("one");
    assert_eq!(answer["body"]["supportsPathsRequest"], true);
    let wrong = json!({"seq": 2, "type": "request", "command": "pause"});
    adapter::write(&mut input, &wrong).expect("it listens");
    let answer = adapter::read(&mut output).expect("an answer").expect("one");
    assert_eq!(answer["success"], false);
    drop(input);
    assert!(child.wait().expect("its end").success());
}
