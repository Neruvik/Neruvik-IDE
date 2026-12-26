//! Runs the plugin as the IDE does.

use neruvik_plugin_api::{VERSION, targets};
use neruvik_plugin_host::{BundledPlugin, Effect, Host, RequestOptions};
use neruvik_plugin_sdk::runtime::Identity;
use neruvik_plugin_sdk::targets::{Form, Kinds, KindsRequest, Os};
use neruvik_wsl::target::{ID, KIND};
use serde_json::json;
use std::fs;
use std::time::Duration;

const BASENAME: &str = "neruvik-wsl";
const WORKER: &str = env!("CARGO_BIN_EXE_neruvik-wsl");

#[test]
fn the_worker_describes_its_kind_and_its_settings() {
    let install = tempfile::tempdir().expect("a directory");
    let executable = format!("{BASENAME}{}", std::env::consts::EXE_SUFFIX);
    fs::copy(WORKER, install.path().join(&executable)).expect("the worker");
    let manifest = json!({
        "id": ID,
        "name": "WSL",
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
    let options = || RequestOptions {
        locale: "en",
        timeout: Duration::from_secs(20),
        effect: Effect::ReadOnly,
    };
    for (os, unavailable) in [
        (Os::Windows, None),
        (Os::Linux, Some("Tylko w systemie Windows")),
    ] {
        let request = KindsRequest {
            os: Some(os),
            locale: "pl".into(),
        };
        let kinds: Kinds = client
            .invoke(targets::KINDS, &request, options())
            .expect("kinds");
        assert!(kinds.is_valid());
        let [kind] = &kinds.kinds[..] else {
            panic!("one kind")
        };
        assert_eq!((&*kind.id, &*kind.name, &*kind.badge), (KIND, "WSL", "W"));
        assert_eq!(kind.description, "Dystrybucja Linuksa na tym komputerze");
        assert_eq!(kind.unavailable.as_deref(), unavailable);
        assert_eq!(kind.through_field, None);
    }
    let target = json!({
        "kind": KIND,
        "settings": {},
        "place": {"root": "C:\\shop", "os": "windows"},
        "locale": "en",
    });
    let form: Form = client
        .invoke(targets::FORM, &target, options())
        .expect("a form");
    assert!(form.is_valid());
    assert_eq!(form.probes.len(), 3);
    assert!(form.probes.iter().all(|probe| probe.command.utf16));
    host.stop();
}
