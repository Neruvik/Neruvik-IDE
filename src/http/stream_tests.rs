//! Event streams from end to end: a local server sends a `text/event-stream` response, the
//! application follows it, and the tests look at what the workspace and the history show.

use super::{
    Protocol, har, history,
    live::{Reason, State},
};
use crate::{App, Context};
use std::{
    fs,
    io::{self, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";

/// What a stream server does after the request came in, one step at a time.
enum Step {
    Send(&'static str),
    Wait(u64),
    /// Send a comment every 50 ms until the client hangs up (or five seconds went by), and
    /// report how it ended.
    UntilHangup,
}

/// Serves one stream on a free port. The thread returns the request it saw, and whether the
/// client hung up on its own.
fn stream_server(steps: Vec<Step>) -> (u16, JoinHandle<(String, bool)>) {
    stream_server_with(HEAD, steps)
}

fn stream_server_with(head: &'static str, steps: Vec<Step>) -> (u16, JoinHandle<(String, bool)>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a connection");
        let mut buffer = [0_u8; 8192];
        let read = stream.read(&mut buffer).expect("a request");
        let seen = String::from_utf8_lossy(&buffer[..read]).into_owned();
        stream.write_all(head.as_bytes()).expect("the head");
        let mut hung_up = false;
        for step in steps {
            match step {
                Step::Send(text) => {
                    stream.write_all(text.as_bytes()).expect("an event");
                    stream.flush().expect("flushed");
                }
                Step::Wait(ms) => thread::sleep(Duration::from_millis(ms)),
                Step::UntilHangup => hung_up = hold_open(&mut stream),
            }
        }
        (seen, hung_up)
    });
    (port, handle)
}

/// Writes comments until the other side closes. True when it did.
fn hold_open(stream: &mut TcpStream) -> bool {
    for _ in 0..100 {
        if stream.write_all(b": ping\n\n").is_err() || stream.flush().is_err() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

pub(super) fn app_in(root: &Path, file: &str) -> (App, Context) {
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.preferences_path = None;
    app.open_project(root, &ctx);
    if let Some(workspace) = app.workspace.as_mut() {
        workspace.trust.http_scripts = true;
    }
    app.open_tab(Path::new(file));
    (app, ctx)
}

/// Polls like the frame loop does until `done` holds.
pub(super) fn until(app: &mut App, ctx: &Context, what: &str, done: impl Fn(&App) -> bool) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(15) {
        app.poll_http(ctx);
        if done(app) {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("gave up waiting for {what}: {}", app.http.result);
}

fn data_of(app: &App) -> Vec<String> {
    app.http.stream.as_ref().map_or_else(Vec::new, |view| {
        view.events
            .iter()
            .map(|received| received.event.data.clone())
            .collect()
    })
}

pub(super) fn history_entry(root: &Path) -> serde_json::Value {
    let files = har::files(&root.join(".neruvik/http/history"));
    assert_eq!(files.len(), 1, "{files:?}");
    let text = fs::read_to_string(&files[0]).expect("a HAR file");
    serde_json::from_str(&text).expect("JSON")
}

#[test]
fn each_event_of_a_stream_shows_in_order_and_is_kept_in_the_history() -> io::Result<()> {
    let (port, server) = stream_server(vec![
        Step::Send("event: progress\ndata: {\"percent\": 20}\nid: 8\n\n"),
        Step::Wait(30),
        Step::Send(
            ": keep-alive\n\ndata: second\ndata: line\r\n\r\nevent: progress\ndata: 3\nid: 10\n\n",
        ),
        Step::Wait(30),
        Step::Send("data: cut off"),
    ]);
    let project = tempfile::tempdir()?;
    // The request is an ordinary GET: nothing in it says that a stream is coming.
    fs::write(
        project.path().join("api.http"),
        format!("GET http://127.0.0.1:{port}/events\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the stream to end", |app| {
        app.http.job.is_none()
    });
    let (seen, _) = server.join().expect("the server");
    assert!(seen.starts_with("GET /events HTTP/1.1"), "{seen}");

    assert_eq!(
        data_of(&app),
        ["{\"percent\": 20}", "second\nline", "3"],
        "the events, in order; the one that was cut off is not an event"
    );
    let view = app
        .http
        .stream
        .as_ref()
        .expect("the stream stays on screen");
    assert_eq!(view.state, State::Closed(Reason::Server));
    assert_eq!(view.count, 3);
    let names: Vec<&str> = view.events.iter().map(|e| e.event.name.as_str()).collect();
    assert_eq!(names, ["progress", "message", "progress"]);
    let ids: Vec<Option<&str>> = view.events.iter().map(|e| e.event.id.as_deref()).collect();
    assert_eq!(ids, [Some("8"), Some("8"), Some("10")]);
    assert_eq!(app.http.protocol, Protocol::Sse);
    assert!(app.http.live.is_none());

    let entry = history_entry(project.path());
    let neruvik = &entry["log"]["entries"][0]["_neruvik"];
    assert_eq!(
        (neruvik["kind"].as_str(), neruvik["events"].as_u64()),
        (Some("sse"), Some(3))
    );
    assert!(neruvik["durationMs"].as_u64().is_some());
    let text = entry["log"]["entries"][0]["response"]["content"]["text"]
        .as_str()
        .expect("the lines");
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle} in {text}"))
    };
    assert!(at("data: {\"percent\": 20}") < at("data: second"));
    assert!(at("data: second") < at("id: 10"));
    assert!(
        text.contains("data: cut off"),
        "every line received is kept: {text}"
    );
    let detail = history::read(&har::files(&project.path().join(".neruvik/http/history"))[0])
        .expect("a HAR file");
    assert_eq!(detail.summary.label(), "SSE");
    Ok(())
}

#[test]
fn stop_ends_a_stream_that_is_open_and_keeps_what_was_received() -> io::Result<()> {
    let (port, server) = stream_server(vec![
        Step::Send("event: message\ndata: hello\nid: 1\n\n"),
        Step::UntilHangup,
    ]);
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!("GET http://127.0.0.1:{port}/events\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the first event", |app| {
        data_of(app) == ["hello"]
    });
    assert!(app.http.job.is_some(), "the stream is still open");
    assert_eq!(
        app.http.stream.as_ref().map(|view| view.state.clone()),
        Some(State::Receiving)
    );
    // Another request cannot be sent over it.
    app.execute_http_at(0, &ctx);
    assert!(app.status.contains("Stop"), "{}", app.status);

    let stopped = Instant::now();
    app.stop_http_stream();
    until(&mut app, &ctx, "the stop", |app| app.http.job.is_none());
    assert!(stopped.elapsed() < Duration::from_secs(2));
    let view = app.http.stream.as_ref().expect("the stream");
    assert_eq!(view.state, State::Closed(Reason::Stopped));
    assert_eq!(data_of(&app), ["hello"]);

    let (_, hung_up) = server.join().expect("the server");
    assert!(hung_up, "the connection was closed, not left open");
    let entry = history_entry(project.path());
    assert_eq!(entry["log"]["entries"][0]["_neruvik"]["kind"], "sse");
    assert_eq!(entry["log"]["entries"][0]["_neruvik"]["events"], 1);
    Ok(())
}

#[test]
fn a_silent_stream_outlives_the_timeout_of_the_request() -> io::Result<()> {
    let (port, server) = stream_server(vec![
        Step::Send("data: before\n\n"),
        Step::Wait(2500),
        Step::Send("data: after\n\n"),
    ]);
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!("# @timeout 1\nGET http://127.0.0.1:{port}/events\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(1, None, &ctx);
    until(&mut app, &ctx, "the stream to end", |app| {
        app.http.job.is_none()
    });
    server.join().expect("the server");
    assert_eq!(data_of(&app), ["before", "after"]);
    assert_eq!(
        app.http.stream.as_ref().map(|view| view.state.clone()),
        Some(State::Closed(Reason::Server))
    );
    Ok(())
}

#[test]
fn a_stream_that_never_sends_anything_shows_as_connected_and_waiting() -> io::Result<()> {
    let (port, server) = stream_server(vec![Step::UntilHangup]);
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!("GET http://127.0.0.1:{port}/events\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the connection", |app| {
        app.http.stream.is_some()
    });
    assert_eq!(
        app.http
            .stream
            .as_ref()
            .map(|view| (view.state.clone(), view.count)),
        Some((State::Waiting, 0))
    );
    app.stop_http_stream();
    until(&mut app, &ctx, "the stop", |app| app.http.job.is_none());
    server.join().expect("the server");
    Ok(())
}

#[test]
fn a_run_lists_a_stream_as_sent_and_does_not_wait_for_it() -> io::Result<()> {
    let (port, server) = stream_server(vec![Step::Send("data: one\n\n"), Step::UntilHangup]);
    let (second, other) = {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("a connection");
            let mut buffer = [0_u8; 4096];
            let _ = stream.read(&mut buffer);
            let body = "{}";
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).expect("a reply");
        });
        (port, handle)
    };
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!(
            "### Events\nGET http://127.0.0.1:{port}/events\n\n### Plain\nGET http://127.0.0.1:{second}/plain\n"
        ),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    let started = Instant::now();
    app.run_all_http(&ctx);
    until(&mut app, &ctx, "the run", |app| {
        app.http.job.is_none()
            && app
                .http
                .batch
                .as_ref()
                .is_some_and(super::runner::Batch::finished)
    });
    assert!(started.elapsed() < Duration::from_secs(5));
    other.join().expect("the second server");
    let (_, hung_up) = server.join().expect("the stream server");
    assert!(hung_up, "the stream was closed, not left open");
    let rows = &app.http.batch.as_ref().expect("results").rows;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        matches!(
            rows[0].state,
            super::runner::State::Done { status: 200, .. }
        ),
        "{:?}",
        rows[0].state
    );
    assert!(
        rows[0]
            .notes
            .iter()
            .any(|note| note.contains("does not follow events")),
        "{:?}",
        rows[0].notes
    );
    assert!(matches!(
        rows[1].state,
        super::runner::State::Done { status: 200, .. }
    ));
    assert!(app.http.stream.is_none());
    Ok(())
}

#[test]
#[cfg(feature = "http-scripts")]
fn a_handler_walks_through_the_events_of_the_ended_stream() -> io::Result<()> {
    let (port, server) = stream_server(vec![Step::Send(
        "event: progress\ndata: {\"percent\": 40}\n\nevent: done\ndata: {\"percent\": 100}\n\n",
    )]);
    let project = tempfile::tempdir()?;
    let script = "> {%\n  let last = null\n  response.body.onEachEvent((e) => { last = e.json().percent; client.log(e.event + ' ' + e.data) })\n  client.global.set('percent', String(last))\n  client.test('Two lines of data', () => client.assert(response.body.lines.filter((l) => l.startsWith('data:')).length === 2))\n  client.test('Status 200', () => client.assert(response.status === 200))\n%}\n";
    fs::write(
        project.path().join("api.http"),
        format!("GET http://127.0.0.1:{port}/events\n\n{script}"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the stream to end", |app| {
        app.http.job.is_none()
    });
    server.join().expect("the server");
    assert_eq!(app.http.captured["percent"].text, "100");
    let run = &app.http.scripts[0];
    assert!(run.report.error.is_none(), "{:?}", run.report.error);
    let logs: Vec<&str> = run
        .report
        .logs
        .iter()
        .map(|log| log.text.as_str())
        .collect();
    assert_eq!(
        logs,
        ["progress {\"percent\": 40}", "done {\"percent\": 100}"]
    );
    assert!(
        run.report.tests.iter().all(|test| test.passed),
        "{:?}",
        run.report.tests
    );
    Ok(())
}

#[test]
fn a_capture_on_a_stream_is_reported_as_unsupported() -> io::Result<()> {
    let (port, server) = stream_server(vec![Step::Send("data: {\"a\": 1}\n\n")]);
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!("# @capture a = body.$.a\nGET http://127.0.0.1:{port}/events\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(1, None, &ctx);
    until(&mut app, &ctx, "the stream to end", |app| {
        app.http.job.is_none()
    });
    server.join().expect("the server");
    assert!(
        app.http
            .notes
            .iter()
            .any(|note| note.contains("# @capture is not supported")),
        "{:?}",
        app.http.notes
    );
    assert!(app.http.captured.is_empty());
    Ok(())
}

#[test]
fn stop_ends_a_server_that_stays_completely_silent() -> io::Result<()> {
    // No comment, no event: nothing wakes the reader, and the request's own timeout is longer
    // than the test waits.
    let (port, server) = stream_server(vec![Step::Wait(3000)]);
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!("# @timeout 2\nGET http://127.0.0.1:{port}/events\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(1, None, &ctx);
    until(&mut app, &ctx, "the connection", |app| {
        app.http.stream.is_some()
    });
    thread::sleep(Duration::from_millis(300));
    let stopped = Instant::now();
    app.stop_http_stream();
    until(&mut app, &ctx, "the stop", |app| app.http.job.is_none());
    assert!(
        stopped.elapsed() < Duration::from_secs(1),
        "{:?}",
        stopped.elapsed()
    );
    assert_eq!(
        app.http.stream.as_ref().map(|view| view.state.clone()),
        Some(State::Closed(Reason::Stopped))
    );
    assert_eq!(
        history_entry(project.path())["log"]["entries"][0]["_neruvik"]["events"],
        0
    );
    server.join().expect("the server");
    Ok(())
}

#[test]
fn a_connection_that_breaks_mid_stream_is_an_error_that_keeps_what_was_received() -> io::Result<()>
{
    // The head promises 10,000 bytes and the server hangs up after one event.
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 10000\r\nConnection: close\r\n\r\n";
    let (port, server) = stream_server_with(head, vec![Step::Send("data: kept\n\n")]);
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!("GET http://127.0.0.1:{port}/events\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the stream to end", |app| {
        app.http.job.is_none()
    });
    server.join().expect("the server");
    let view = app.http.stream.as_ref().expect("the stream");
    assert!(
        matches!(view.state, State::Closed(Reason::Failed(_))),
        "{:?}",
        view.state
    );
    assert_eq!(data_of(&app), ["kept"]);
    assert!(
        app.http
            .notes
            .iter()
            .any(|note| note.contains("The stream was interrupted")),
        "{:?}",
        app.http.notes
    );
    let entry = history_entry(project.path());
    assert_eq!(entry["log"]["entries"][0]["_neruvik"]["events"], 1);
    assert!(
        entry["log"]["entries"][0]["response"]["content"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("data: kept"))
    );
    Ok(())
}

#[test]
fn an_ordinary_request_that_is_slow_is_not_called_a_stream() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a connection");
        let mut buffer = [0_u8; 4096];
        let _ = stream.read(&mut buffer);
        thread::sleep(Duration::from_millis(500));
        let reply = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        stream.write_all(reply.as_bytes()).expect("a reply");
    });
    let project = tempfile::tempdir()?;
    fs::write(
        project.path().join("api.http"),
        format!("GET http://127.0.0.1:{port}/slow\n"),
    )?;
    let (mut app, ctx) = app_in(project.path(), "api.http");
    app.start_http(0, None, &ctx);
    assert!(app.http.job.is_some());
    app.execute_http_at(0, &ctx);
    app.run_all_http(&ctx);
    assert!(!app.status.contains("stream"), "{}", app.status);
    assert!(!app.http.stream_open());
    until(&mut app, &ctx, "the response", |app| app.http.job.is_none());
    server.join().expect("the server");
    assert!(app.http.stream.is_none());
    Ok(())
}
