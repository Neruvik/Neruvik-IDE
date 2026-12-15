use neruvik_elastic::worker::{Reply, Request};
use neruvik_elastic::{Auth, Config};
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::path::Path;

const WORKER: &str = env!("CARGO_BIN_EXE_neruvik-elastic");

#[test]
fn the_worker_returns_status_and_a_reply_larger_than_a_pipe() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let config = Config {
        url: format!("http://{}", listener.local_addr()?),
        ..Config::default()
    };
    let server = std::thread::spawn(move || -> io::Result<()> {
        let (mut socket, _) = listener.accept()?;
        let mut buf = [0; 4096];
        let count = socket.read(&mut buf)?;
        assert!(buf[..count].starts_with(b"GET /_search "));
        let body = "x".repeat(256 * 1024);
        write!(
            socket,
            "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    });
    let job = Request::new(&config, None, &reqwest::Method::GET, "/_search", "");
    let Reply::V1(result) = job.send(Path::new(WORKER))?;
    let response = result.expect("local server");
    assert_eq!(response.code, 403);
    assert_eq!(response.body.len(), 256 * 1024);
    server.join().expect("server thread")
}

#[test]
fn no_auth_discards_secrets_and_missing_workers_fail() -> io::Result<()> {
    let config = Config {
        auth: Auth::None,
        ..Config::default()
    };
    let job = Request::new(&config, Some("unused"), &reqwest::Method::GET, "/", "");
    assert!(!serde_json::to_string(&job)?.contains("unused"));
    assert!(
        job.send(&Path::new(WORKER).with_extension("missing"))
            .is_err()
    );
    Ok(())
}

#[test]
fn local_trust_path_survives_the_wire_but_not_project_serialization() -> io::Result<()> {
    let config = Config {
        url: "https://localhost".into(),
        ca_file: "relative.pem".into(),
        ..Config::default()
    };
    assert!(!serde_json::to_string(&config)?.contains("relative.pem"));
    let job = Request::new(&config, None, &reqwest::Method::GET, "/", "");
    let Reply::V1(result) = job.send(Path::new(WORKER))?;
    assert_eq!(
        result.err(),
        config
            .ca_path(&url::Url::parse(&config.url).expect("url"))
            .err()
    );
    Ok(())
}
