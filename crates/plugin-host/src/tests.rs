use super::{Error, Host, Status};
use neruvik_plugin_api::elastic::Config;
use neruvik_plugin_api::{Execute, Identity, Manifest};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

fn worker(mode: &str) -> io::Result<(Host, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    let executable = "neruvik-elastic";
    let binary = dir.path().join(executable);
    std::fs::write(&binary, include_str!("../fixtures/worker.py"))?;
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))?;
    std::fs::write(dir.path().join("mode"), mode)?;
    let identity = Identity::elastic();
    let manifest = Manifest {
        id: identity.id,
        name: "Elasticsearch".into(),
        version: "0.1.0".into(),
        protocol_version: identity.protocol_version,
        capabilities: identity.capabilities,
        executable: executable.into(),
    };
    std::fs::write(
        dir.path().join("neruvik-elastic.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    Ok((Host::installed_at(dir.path().to_owned()), dir))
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
