use neruvik_plugin_api::elastic::{Auth, Config};
use neruvik_plugin_api::{Execute, Identity, Manifest};
use neruvik_plugin_host::{Error, Host, Status};
use reqwest::Method;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

const WORKER: &str = env!("CARGO_BIN_EXE_neruvik-elastic");

fn installation() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let executable = format!("neruvik-elastic{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(WORKER, dir.path().join(&executable))?;
    let identity = Identity::elastic();
    let manifest = Manifest {
        id: identity.id,
        name: "Elasticsearch".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol_version: identity.protocol_version,
        capabilities: identity.capabilities,
        executable,
        permissions: vec![],
        dependencies: vec![],
    };
    std::fs::write(
        dir.path().join("neruvik-elastic.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    Ok(dir)
}

fn config(listener: &TcpListener) -> io::Result<Config> {
    Ok(Config {
        url: format!("http://{}", listener.local_addr()?),
        ..Config::default()
    })
}

fn headers(stream: &mut TcpStream) -> io::Result<String> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
    }
    String::from_utf8(header).map_err(io::Error::other)
}

fn accept(listener: &TcpListener) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false)?;
                return Ok(socket);
            }
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}

fn respond(socket: &mut TcpStream, status: &str, body: &str) -> io::Result<()> {
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn pid(host: &Host) -> u32 {
    let Status::Running { pid, .. } = host.status() else {
        panic!("expected running worker, got {:?}", host.status());
    };
    pid
}

fn wait_stopped(host: &Host) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while host.status() == Status::Stopping && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_ne!(host.status(), Status::Stopping);
}

#[test]
fn simultaneous_first_requests_match_reversed_replies_and_keep_one_worker() -> io::Result<()> {
    let install = installation()?;
    let host = Host::installed_at(install.path().to_owned());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let config = config(&listener)?;
    let server = std::thread::spawn(move || -> io::Result<()> {
        let mut first = accept(&listener)?;
        let first_headers = headers(&mut first)?;
        let mut second = accept(&listener)?;
        let second_headers = headers(&mut second)?;
        for (request, socket) in [(second_headers, &mut second), (first_headers, &mut first)] {
            if request.starts_with("GET /_search ") {
                respond(socket, "403 Forbidden", &"x".repeat(256 * 1024))?;
            } else {
                assert!(request.starts_with("GET /_cat/indices "));
                respond(
                    socket,
                    "200 OK",
                    r#"[{"index":"products","docs.count":"42"}]"#,
                )?;
            }
        }
        let mut third = accept(&listener)?;
        assert!(headers(&mut third)?.starts_with("GET / "));
        respond(&mut third, "200 OK", "{}")
    });
    let client = host.client();
    std::thread::scope(|scope| {
        let search = scope.spawn(|| {
            client
                .execute(
                    &Execute::new(&config, None, &Method::GET, "/_search", ""),
                    "en",
                )
                .expect("search reply")
        });
        let indices = client
            .execute(
                &Execute::new(&config, None, &Method::GET, "/_cat/indices", ""),
                "en",
            )
            .expect("indices reply");
        let search = search.join().expect("search thread");
        assert_eq!(search.code, 403);
        assert_eq!(search.body.len(), 256 * 1024);
        assert_eq!(indices.code, 200);
        assert!(indices.body.contains("products"));
        assert!(indices.headers.iter().any(|(key, _)| key == "content-type"));
    });
    let running = pid(&host);
    assert_eq!(
        client
            .execute(&Execute::new(&config, None, &Method::GET, "/", ""), "en")
            .unwrap()
            .code,
        200
    );
    assert_eq!(pid(&host), running);
    server.join().unwrap()
}

#[test]
fn disable_during_write_discards_late_replies_and_reenable_uses_a_new_worker() -> io::Result<()> {
    let install = installation()?;
    exercise_shutdown(install.path())
}

#[test]
#[ignore = "requires a staged or extracted distribution"]
fn packaged_worker_lifecycle() -> io::Result<()> {
    let path = std::env::var_os("NERUVIK_QA_PACKAGED_BIN_DIR").ok_or_else(|| {
        io::Error::other("set NERUVIK_QA_PACKAGED_BIN_DIR to the package's binary directory")
    })?;
    exercise_shutdown(Path::new(&path))
}

fn exercise_shutdown(path: &Path) -> io::Result<()> {
    let mut host = Host::installed_at(path.to_owned());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let config = config(&listener)?;
    let (observed, wrote) = std::sync::mpsc::channel();
    let (release, proceed) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || -> io::Result<()> {
        let mut write = accept(&listener)?;
        assert!(headers(&mut write)?.starts_with("POST /_bulk "));
        observed.send(()).expect("test waits for first request");
        proceed
            .recv_timeout(Duration::from_secs(5))
            .expect("test finishes disabling");
        let _ = respond(&mut write, "200 OK", "{}");
        let mut read = accept(&listener)?;
        assert!(headers(&mut read)?.starts_with("GET / "));
        respond(&mut read, "200 OK", "{}")
    });
    let old = host.client();
    let first = std::thread::scope(|scope| {
        let outcome = scope.spawn(|| {
            old.execute(
                &Execute::new(&config, None, &Method::POST, "/_bulk", "{\"index\":{}}\n{}"),
                "en",
            )
        });
        wrote
            .recv_timeout(Duration::from_secs(5))
            .expect("the fixture receives the write");
        let first = pid(&host);
        host.set_enabled(false);
        assert!(matches!(
            outcome.join().expect("wait for the pending write"),
            Err(Error::OutcomeUnknown)
        ));
        assert_eq!(host.status(), Status::Disabled);
        assert!(matches!(
            host.client()
                .execute(&Execute::new(&config, None, &Method::GET, "/", ""), "en"),
            Err(Error::Disabled)
        ));
        first
    });
    release
        .send(())
        .expect("the fixture can return a late reply");
    host.set_enabled(true);
    wait_stopped(&host);
    assert!(matches!(
        old.execute(&Execute::new(&config, None, &Method::GET, "/", ""), "en"),
        Err(Error::Stopped)
    ));
    assert_eq!(
        host.client()
            .execute(&Execute::new(&config, None, &Method::GET, "/", ""), "en")
            .expect("read after re-enable")
            .code,
        200
    );
    assert_ne!(pid(&host), first);
    host.stop();
    wait_stopped(&host);
    assert_eq!(host.status(), Status::Stopped);
    server.join().expect("the fixture observes both requests")
}

#[test]
fn anonymous_credentials_are_omitted_and_trusted_ca_stays_out_of_settings() -> io::Result<()> {
    let config = Config {
        url: "https://localhost".into(),
        auth: Auth::None,
        ca_file: "relative.pem".into(),
        ..Config::default()
    };
    let request = Execute::new(&config, Some("secret-sentinel"), &Method::GET, "/", "");
    let project = serde_json::to_string(&config)?;
    let wire = serde_json::to_value(&request)?;
    assert!(!project.contains("relative.pem"));
    assert_eq!(wire["trusted_ca"], "relative.pem");
    assert!(!wire.to_string().contains("secret-sentinel"));
    assert!(wire.get("secret").is_none());
    let install = installation()?;
    let host = Host::installed_at(install.path().to_owned());
    assert!(
        matches!(host.client().execute(&request, "en"), Err(Error::Backend(message)) if message.contains("absolute"))
    );
    Ok(())
}

#[test]
fn a_write_with_a_lost_http_reply_is_never_replayed() -> io::Result<()> {
    let install = installation()?;
    let host = Host::installed_at(install.path().to_owned());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let config = config(&listener)?;
    let (accepted, received) = std::sync::mpsc::channel();
    let (check, reply_finished) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut socket = accept(&listener).unwrap();
        assert!(headers(&mut socket).unwrap().starts_with("POST /_bulk "));
        // Drain the small body so the request has reached the fixture before the reset.
        let mut body = [0; 3];
        socket.read_exact(&mut body).unwrap();
        assert_eq!(&body, b"{}\n");
        drop(socket);
        accepted.send(()).unwrap();
        reply_finished.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock)
        );
    });
    let outcome = host.client().execute(
        &Execute::new(&config, None, &Method::POST, "/_bulk", "{}"),
        "en",
    );
    received.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(matches!(outcome, Err(Error::OutcomeUnknown)));
    check.send(()).unwrap();
    server.join().unwrap();
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn restart_loads_a_replaced_executable_in_the_same_host() -> io::Result<()> {
    let install = installation()?;
    let executable = install.path().join("neruvik-elastic");
    std::fs::write(
        &executable,
        include_bytes!("../../plugin-host/fixtures/worker.py"),
    )?;
    std::fs::write(install.path().join("mode"), "normal")?;

    let mut host = Host::installed_at(install.path().to_owned());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let request = Execute::new(&config(&listener)?, None, &Method::GET, "/", "");
    let old = host.client();
    assert_eq!(old.execute(&request, "en").unwrap().body, "current");
    let first = pid(&host);
    host.stop();
    wait_stopped(&host);
    assert_eq!(host.status(), Status::Stopped);
    assert!(
        !std::path::Path::new("/proc")
            .join(first.to_string())
            .exists()
    );

    std::fs::copy(WORKER, executable)?;
    host.restart();
    assert!(matches!(old.execute(&request, "en"), Err(Error::Stopped)));
    let server = std::thread::spawn(move || -> io::Result<()> {
        let mut socket = accept(&listener)?;
        assert!(headers(&mut socket)?.starts_with("GET / "));
        respond(&mut socket, "200 OK", r#"{"version":"replacement"}"#)
    });
    let reply = host.client().execute(&request, "en").unwrap();
    server.join().unwrap()?;
    let body: serde_json::Value = serde_json::from_str(&reply.body)?;
    assert_eq!(body["version"], "replacement");
    assert_ne!(pid(&host), first);
    Ok(())
}

#[test]
fn rest_view_mount_execute_intent_and_unmount_share_the_worker() -> io::Result<()> {
    use neruvik_plugin_api::ui::{Action, Event, Mount, Unmount};

    let dir = installation()?;
    let host = Host::installed_at(dir.path().into());
    let client = host.client();
    let mount = Mount {
        view: "elastic.rest".into(),
        locale: "en".into(),
    };
    let view = client.mount_view(&mount).expect("REST snapshot");
    let worker_pid = pid(&host);
    assert_eq!(view.id, "elastic.rest");
    assert!(view.outputs.iter().any(|tab| tab.source == "headers"));
    let event = Event {
        view: view.id,
        revision: view.revision,
        action: "run".into(),
        fields: [
            ("method".into(), "POST".into()),
            ("path".into(), "/_bulk".into()),
            ("body".into(), "{\"index\":{}}\n{}".into()),
        ]
        .into(),
    };
    let patch = client.view_event(&event, "en").expect("execute intent");
    let Some(Action::ElasticsearchRequest { query }) = patch.action else {
        panic!("run should prepare a query");
    };
    assert_eq!(query, "POST /_bulk\n{\"index\":{}}\n{}");
    assert_eq!(pid(&host), worker_pid);
    client
        .unmount_view(&Unmount {
            view: event.view,
            revision: event.revision,
        })
        .expect("unmount REST");
    Ok(())
}

#[test]
fn navigation_and_diagnostics_use_the_workers_definition() -> io::Result<()> {
    use neruvik_plugin_api::elastic::{DIAGNOSTICS_VIEW, Diagnostic, NAVIGATION_VIEW, Page};
    use neruvik_plugin_api::ui::{Action, ControlKind, Event, Mount, Unmount};

    let dir = installation()?;
    let host = Host::installed_at(dir.path().into());
    let client = host.client();
    let navigation = client
        .mount_view(&Mount {
            view: NAVIGATION_VIEW.into(),
            locale: "pl".into(),
        })
        .expect("navigation snapshot");
    assert!(navigation.sections[0].controls.iter().any(|control| {
        control.id == "indices"
            && matches!(&control.kind, ControlKind::Button { label } if label == "Indeksy")
    }));
    let worker_pid = pid(&host);
    let intent = client
        .view_event(
            &Event {
                view: navigation.id.clone(),
                revision: navigation.revision,
                action: "indices".into(),
                fields: std::collections::BTreeMap::new(),
            },
            "pl",
        )
        .expect("navigation intent");
    assert!(matches!(
        intent.action,
        Some(Action::OpenElasticsearchPage {
            page: Page::Indices
        })
    ));
    client
        .unmount_view(&Unmount {
            view: navigation.id,
            revision: navigation.revision,
        })
        .expect("unmount navigation");

    let diagnostics = client
        .mount_view(&Mount {
            view: DIAGNOSTICS_VIEW.into(),
            locale: "en".into(),
        })
        .expect("diagnostics snapshot");
    let patch = client
        .view_event(
            &Event {
                view: diagnostics.id,
                revision: diagnostics.revision,
                action: "pending".into(),
                fields: std::collections::BTreeMap::new(),
            },
            "en",
        )
        .expect("diagnostics intent");
    assert!(matches!(
        patch.action,
        Some(Action::ElasticsearchDiagnostic { diagnostic: Diagnostic::Pending, path })
            if path == "/_cluster/pending_tasks"
    ));
    assert_eq!(pid(&host), worker_pid);
    Ok(())
}

#[test]
fn workspace_views_prepare_requests_and_release_independent_mounts() -> io::Result<()> {
    use neruvik_plugin_api::elastic::{
        ANALYSIS_VIEW, INDICES_VIEW, OVERVIEW_VIEW, WorkspaceAction,
    };
    use neruvik_plugin_api::ui::{Action, Mount, Unmount};

    let dir = installation()?;
    let host = Host::installed_at(dir.path().into());
    let client = host.client();
    let mount = |view: &str| {
        client.mount_view(&Mount {
            view: view.into(),
            locale: "en".into(),
        })
    };
    let overview = mount(OVERVIEW_VIEW).unwrap();
    let indices = mount(INDICES_VIEW).unwrap();
    let analysis = mount(ANALYSIS_VIEW).unwrap();
    let worker_pid = pid(&host);
    let regions: Vec<_> = overview
        .sections
        .iter()
        .map(|section| section.id.as_str())
        .collect();
    assert_eq!(
        regions,
        [
            "heading",
            "health",
            "inventory",
            "trends",
            "shards",
            "response"
        ]
    );
    let fire = |view, action, fields| view_action(&client, view, action, fields);
    assert!(matches!(
        fire(&overview, "refresh", &[]).unwrap().action,
        Some(Action::ElasticsearchWorkspace {
            action: WorkspaceAction::RefreshOverview
        })
    ));
    let close = |view: &neruvik_plugin_api::ui::View| {
        client
            .unmount_view(&Unmount {
                view: view.id.clone(),
                revision: view.revision,
            })
            .unwrap();
    };
    close(&overview);
    assert!(matches!(
        fire(&overview, "refresh", &[]),
        Err(Error::StaleView)
    ));

    assert!(matches!(
        fire(&indices, "inspect", &[("index", "products")]).unwrap().action,
        Some(Action::ElasticsearchWorkspace { action: WorkspaceAction::InspectIndex { name, request, shards } })
            if name == "products"
                && request.path == "/products?include_defaults=true"
                && shards.starts_with("/_cat/shards/products?")
    ));
    assert!(matches!(
        fire(&indices, "manage", &[("index", "products")]).unwrap().action,
        Some(Action::ElasticsearchWorkspace { action: WorkspaceAction::ManageIndex { name } })
            if name == "products"
    ));
    assert!(fire(&indices, "manage", &[("index", "products-*")]).is_err());
    assert!(fire(&indices, "delete-index", &[("index", "products-*")]).is_err());
    assert!(matches!(
        fire(&indices, "add-alias", &[("index", "products"), ("alias", "catalog")]).unwrap().action,
        Some(Action::ElasticsearchWorkspace { action: WorkspaceAction::ChangeIndex { request } })
            if request.path == "/_aliases" && request.body.contains("catalog")
    ));

    close(&indices);
    close(&analysis);
    assert_eq!(pid(&host), worker_pid);
    Ok(())
}

fn view_action(
    client: &neruvik_plugin_host::Client,
    view: &neruvik_plugin_api::ui::View,
    action: &str,
    fields: &[(&str, &str)],
) -> Result<neruvik_plugin_api::ui::Patch, Error> {
    client.view_event(
        &neruvik_plugin_api::ui::Event {
            view: view.id.clone(),
            revision: view.revision,
            action: action.into(),
            fields: fields
                .iter()
                .map(|(key, value)| ((*key).into(), (*value).into()))
                .collect(),
        },
        "en",
    )
}

#[test]
fn analysis_actions_build_profile_and_explain_requests() -> io::Result<()> {
    use neruvik_plugin_api::elastic::{ANALYSIS_VIEW, WorkspaceAction};
    use neruvik_plugin_api::ui::{Action, Mount};

    let dir = installation()?;
    let host = Host::installed_at(dir.path().into());
    let client = host.client();
    let analysis = client
        .mount_view(&Mount {
            view: ANALYSIS_VIEW.into(),
            locale: "en".into(),
        })
        .unwrap();
    assert_eq!(
        analysis.sections.last().map(|section| section.id.as_str()),
        Some("explanation")
    );
    let fire = |action, fields: &[(&str, &str)]| view_action(&client, &analysis, action, fields);
    let Some(Action::ElasticsearchWorkspace {
        action: WorkspaceAction::Profile { request },
    }) = fire(
        "run-profile",
        &[
            ("target", "logs-*"),
            ("body", r#"{"query":{"term":{"status":"ok"}},"size":4}"#),
        ],
    )
    .unwrap()
    .action
    else {
        panic!("profile should prepare a request");
    };
    assert_eq!(request.path, "/logs-*/_search");
    let body: serde_json::Value = serde_json::from_str(&request.body)?;
    assert_eq!(body["size"], 4);
    assert_eq!(body["profile"], true);
    assert!(matches!(
        fire("run-explain", &[("index", "logs-2026"), ("id", "a/b"), ("routing", "tenant one"), ("body", &request.body)]).unwrap().action,
        Some(Action::ElasticsearchWorkspace { action: WorkspaceAction::Explain { request } })
            if request.path == "/logs-2026/_explain/a%2Fb?routing=tenant%20one"
                && serde_json::from_str::<serde_json::Value>(&request.body).unwrap()
                    == serde_json::json!({"query":{"term":{"status":"ok"}}})
    ));
    assert!(
        fire(
            "run-explain",
            &[("index", "logs-2026"), ("id", "a/b"), ("body", "[]")],
        )
        .is_err()
    );
    Ok(())
}
