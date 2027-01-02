use super::{
    BundledPlugin, Effect, Error, Host, ManifestError, RequestOptions, Runtime, Session, Status,
};
use neruvik_plugin_api::elastic::Config;
use neruvik_plugin_api::{Execute, Identity, Manifest};
use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

fn worker(mode: &str) -> io::Result<(Host, tempfile::TempDir)> {
    registered_worker(mode, "neruvik-elastic", Identity::elastic())
}

fn registered_worker(
    mode: &str,
    executable: &'static str,
    identity: Identity,
) -> io::Result<(Host, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join(executable);
    std::fs::write(&binary, include_str!("../fixtures/worker.py"))?;
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))?;
    std::fs::write(dir.path().join("mode"), mode)?;
    let plugin = BundledPlugin::new(executable, identity.clone());
    let manifest = Manifest {
        id: identity.id,
        name: "Elasticsearch".into(),
        version: "0.1.0".into(),
        protocol_version: identity.protocol_version,
        capabilities: identity.capabilities,
        executable: executable.into(),
        permissions: vec![],
        dependencies: vec![],
    };
    std::fs::write(
        dir.path().join(format!("{executable}.json")),
        serde_json::to_vec(&manifest)?,
    )?;
    Ok((
        Host::installed_bundled_at(plugin, dir.path().to_owned()),
        dir,
    ))
}

fn execute(method: &str) -> Execute<'static> {
    Execute::new(
        &Config::default(),
        None,
        &method.parse().expect("valid HTTP method"),
        "/",
        "",
    )
}

#[test]
fn rejects_an_incompatible_handshake_before_sending_any_requests() -> io::Result<()> {
    let (host, dir) = worker("incompatible")?;
    let mut request = execute("GET");
    request.secret = Some("credential-sentinel".into());
    assert!(matches!(
        host.client().execute(&request, "en"),
        Err(Error::Incompatible)
    ));
    assert!(!dir.path().join("execute").exists());
    Ok(())
}

#[test]
fn late_and_unknown_replies_cannot_complete_another_request() -> io::Result<()> {
    let (host, dir) = worker("late")?;
    let client = host.client();
    let timeout = Duration::from_millis(100);
    let mut slow = execute("GET");
    slow.path = "/slow".into();
    assert!(matches!(
        client.execute_with_timeout(&slow, "en", timeout),
        Err(Error::Timeout)
    ));
    let next = client.execute(&execute("GET"), "en").expect("second reply");
    assert_eq!(next.body, "current");
    assert!(dir.path().join("cancel").is_file());
    Ok(())
}

#[test]
fn corrupt_reply_after_write_stops_the_session_without_replay() -> io::Result<()> {
    let (host, dir) = worker("corrupt")?;
    let client = host.client();
    assert!(matches!(
        client.execute(&execute("POST"), "en"),
        Err(Error::OutcomeUnknown)
    ));
    assert!(matches!(
        client.execute(&execute("GET"), "en"),
        Err(Error::Failed)
    ));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("execute"))?,
        "call\n"
    );
    Ok(())
}

#[test]
fn broken_stdin_fails_without_waiting_for_the_execution_deadline() -> io::Result<()> {
    let (host, _dir) = worker("closed-input")?;
    let result = host
        .client()
        .execute_with_timeout(&execute("GET"), "en", Duration::from_secs(2));
    assert!(matches!(result, Err(Error::Failed)));
    Ok(())
}

#[test]
fn stop_reaps_worker_that_ignores_shutdown_and_exit() -> io::Result<()> {
    let (mut host, dir) = worker("hang")?;
    host.client().execute(&execute("GET"), "en").unwrap();
    let Status::Running { pid, .. } = host.status() else {
        panic!("worker should be running");
    };
    host.stop();
    let deadline = Instant::now() + Duration::from_secs(3);
    while host.status() == Status::Stopping && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(host.status(), Status::Stopped);
    assert!(dir.path().join("shutdown").exists());
    assert!(!std::path::Path::new("/proc").join(pid.to_string()).exists());
    Ok(())
}

fn wait_for(condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "worker transition timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn disabling_interrupts_an_active_read_and_blocks_new_requests() -> io::Result<()> {
    let (mut host, dir) = worker("late")?;
    let client = host.client();
    let pending = std::thread::spawn(move || {
        let mut request = execute("GET");
        request.path = "/slow".into();
        client.execute_with_timeout(&request, "en", Duration::from_secs(10))
    });
    let trace = dir.path().join("execute");
    wait_for(|| trace.is_file());
    let Status::Running { pid, .. } = host.status() else {
        panic!("expected an active worker");
    };
    host.set_enabled(false);
    assert!(matches!(pending.join().unwrap(), Err(Error::Stopped)));
    assert_eq!(host.status(), Status::Disabled);
    wait_for(|| !std::path::Path::new("/proc").join(pid.to_string()).exists());
    assert!(matches!(
        host.client().execute(&execute("GET"), "en"),
        Err(Error::Disabled)
    ));
    assert_eq!(std::fs::read_to_string(&trace)?, "call\n");

    host.set_enabled(true);
    wait_for(|| matches!(host.status(), Status::Idle { .. }));
    let reply = host.client().execute(&execute("GET"), "en").unwrap();
    assert_eq!(reply.body, "current");
    Ok(())
}

#[test]
fn crashed_worker_recovers_only_after_explicit_restart() -> io::Result<()> {
    let (mut host, dir) = worker("crash")?;
    let client = host.client();
    let request = execute("GET");
    assert!(matches!(client.execute(&request, "en"), Err(Error::Failed)));
    assert_eq!(host.status(), Status::Failed(Error::Failed));
    let started = dir.path().join("started");
    let old_pid = std::fs::read_to_string(&started)?;
    std::fs::write(dir.path().join("mode"), "normal")?;
    assert!(matches!(client.execute(&request, "en"), Err(Error::Failed)));
    host.restart();
    assert!(matches!(
        client.execute(&request, "en"),
        Err(Error::Stopped)
    ));
    assert_eq!(
        host.client().execute(&request, "en").unwrap().body,
        "current"
    );
    assert_ne!(std::fs::read_to_string(started)?, old_pid);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("execute"))?,
        "call\ncall\n"
    );
    Ok(())
}

#[test]
fn incompatible_manifest_prevents_process_launch() -> io::Result<()> {
    let (host, dir) = worker("normal")?;
    let path = dir.path().join("neruvik-elastic.json");
    let mut manifest: Manifest = serde_json::from_slice(&std::fs::read(&path)?)?;
    manifest.protocol_version += 1;
    std::fs::write(path, serde_json::to_vec(&manifest)?)?;
    assert!(matches!(
        host.client().execute(&execute("GET"), "en"),
        Err(Error::Incompatible)
    ));
    assert!(!dir.path().join("started").exists());
    Ok(())
}

#[test]
fn invalid_sdk_declarations_prevent_launch() -> io::Result<()> {
    let cases = [
        (
            serde_json::json!({"permissions": ["process_spawn"]}),
            ManifestError::Invalid,
        ),
        (
            serde_json::json!({"permissions": ["workspace_write"]}),
            ManifestError::PermissionNotAllowed,
        ),
        (
            serde_json::json!({"dependencies": [{"id": "test.missing", "version": "^1"}]}),
            ManifestError::MissingDependency,
        ),
        (
            serde_json::json!({"dependencies": [{"id": "neruvik.elasticsearch", "version": "*"}]}),
            ManifestError::DependencyCycle,
        ),
    ];
    for (fields, error) in cases {
        let (host, dir) = worker("normal")?;
        let path = dir.path().join("neruvik-elastic.json");
        let mut document: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        for (field, value) in fields.as_object().unwrap() {
            document[field] = value.clone();
        }
        std::fs::write(path, serde_json::to_vec(&document)?)?;
        assert_eq!(
            host.client().execute(&execute("GET"), "en").err(),
            Some(Error::Manifest(error)),
        );
        assert!(!dir.path().join("started").exists());
    }
    Ok(())
}

#[test]
fn reload_uses_the_new_snapshot_and_action_and_rejects_the_old_client() -> io::Result<()> {
    use neruvik_plugin_api::ui::{Action, Event, Mount};

    let (mut host, dir) = worker("before")?;
    let original = host.client();
    let mount = Mount {
        view: "test".into(),
        locale: "en".into(),
    };
    let before = original.mount_view(&mount).expect("first snapshot");
    assert_eq!(before.outputs[0].label, "before");
    let event = Event {
        view: mount.view.clone(),
        revision: before.revision,
        action: "run".into(),
        fields: std::collections::BTreeMap::new(),
    };

    let first_pid = std::fs::read_to_string(dir.path().join("started"))?;
    std::fs::write(dir.path().join("mode"), "after")?;
    host.restart();
    let deadline = Instant::now() + Duration::from_secs(3);
    while host.status() == Status::Stopping && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(
        original.view_event(&event, "en"),
        Err(Error::Stopped)
    ));
    let client = host.client();
    let after = client.mount_view(&mount).expect("replacement snapshot");
    assert_eq!(after.outputs[0].label, "after");
    assert_ne!(
        std::fs::read_to_string(dir.path().join("started"))?,
        first_pid
    );
    let Some(Action::ElasticsearchRequest { query }) = client
        .view_event(&event, "en")
        .expect("replacement action")
        .action
    else {
        panic!("worker should return an Elasticsearch request");
    };
    assert_eq!(query, "GET /after");
    Ok(())
}

#[test]
fn mismatched_patch_requires_a_new_snapshot_and_cannot_dispatch_an_action() -> io::Result<()> {
    use neruvik_plugin_api::ui::Event;

    let event = Event {
        view: "test".into(),
        revision: 1,
        action: "run".into(),
        fields: std::collections::BTreeMap::new(),
    };
    for (mode, expected) in [
        ("invalid-patch", Error::StaleView),
        ("invalid-replacement", Error::Incompatible),
    ] {
        let (host, _dir) = worker(mode)?;
        assert_eq!(host.client().view_event(&event, "en").err(), Some(expected));
    }
    Ok(())
}

#[test]
fn a_panel_with_fields_is_refused_until_the_plugin_declares_them() -> io::Result<()> {
    use neruvik_plugin_api::ui::{CAPABILITY, FIELDS_CAPABILITY, Mount};
    let mount = Mount {
        view: "test".into(),
        locale: "en".into(),
    };
    let identity = |capabilities: &[&str]| Identity {
        id: "example.form".into(),
        protocol_version: neruvik_plugin_api::VERSION,
        capabilities: capabilities.iter().map(|name| (*name).into()).collect(),
    };
    let (old, _old_dir) = registered_worker("fields", "form", identity(&[CAPABILITY]))?;
    let refused = old.client().mount_view(&mount).err();
    assert_eq!(refused, Some(Error::Incompatible));
    let both = identity(&[CAPABILITY, FIELDS_CAPABILITY]);
    let (new, _new_dir) = registered_worker("fields", "form", both)?;
    let view = new
        .client()
        .mount_view(&mount)
        .expect("a view with a field");
    assert!(view.sections[0].is_row());
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn a_temporarily_busy_launcher_can_start_after_the_writer_closes() -> io::Result<()> {
    let (host, dir) = worker("normal")?;
    let executable = dir.path().join("neruvik-elastic");
    let writer = std::fs::OpenOptions::new().write(true).open(executable)?;
    let client = host.client();
    let result = std::thread::scope(|scope| {
        let reply = scope.spawn(|| client.execute(&execute("GET"), "en"));
        let deadline = Instant::now() + Duration::from_secs(2);
        while host.status() != Status::Starting && Instant::now() < deadline {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(40));
        drop(writer);
        reply.join().expect("client finishes")
    });
    assert_eq!(
        result.expect("launcher starts once the writer closes").body,
        "current"
    );
    Ok(())
}

#[test]
fn disabling_one_plugin_keeps_other_plugins_running() -> io::Result<()> {
    let (mut elastic, _elastic_dir) = worker("normal")?;
    let (echo, _echo_dir) = registered_worker(
        "normal",
        "echo",
        Identity {
            id: "example.echo".into(),
            protocol_version: neruvik_plugin_api::VERSION,
            capabilities: vec!["example/echo".into()],
        },
    )?;
    let elastic_client = elastic.client();
    let echo_client = echo.client();
    let options = RequestOptions {
        locale: "en",
        timeout: Duration::from_secs(2),
        effect: Effect::ReadOnly,
    };
    elastic_client
        .execute(&execute("GET"), "en")
        .expect("Elasticsearch runs");
    let result: String = echo_client
        .invoke("example/echo", &"first", options)
        .expect("echo runs");
    assert_eq!(result, "first");
    let (
        Status::Running {
            pid: elastic_pid, ..
        },
        Status::Running { pid: echo_pid, .. },
    ) = (elastic.status(), echo.status())
    else {
        panic!("both plugin processes should be running");
    };
    assert_ne!(elastic_pid, echo_pid);
    elastic.set_enabled(false);
    assert_eq!(elastic.status(), Status::Disabled);
    assert!(matches!(
        elastic_client.execute(&execute("GET"), "en"),
        Err(Error::Disabled)
    ));
    let result: String = echo_client
        .invoke("example/echo", &"second", options)
        .expect("echo stays running");
    assert_eq!(result, "second");
    assert!(matches!(echo.status(), Status::Running { pid, .. } if pid == echo_pid));
    Ok(())
}

#[test]
fn a_worker_that_dies_before_a_request_is_sent_is_not_taken_for_a_stopped_one() {
    let (outbox, _outgoing) = mpsc::sync_channel(1);
    let session = Session {
        runtime: Mutex::new(Runtime {
            status: Status::Running {
                version: "0.1.0".into(),
                pid: 1,
            },
            reaped: false,
            stop: false,
            next_id: 3,
            pending: BTreeMap::new(),
        }),
        changed: Condvar::new(),
        outbox,
    };
    let (id, reply) = session.reserve(false).unwrap();
    session.finished(Error::Failed);
    let sent = session.send(id, Vec::new());
    assert!(sent.is_ok(), "{sent:?}");
    let answer = reply.recv().unwrap();
    assert!(matches!(answer, Err(Error::Failed)), "{answer:?}");
}
