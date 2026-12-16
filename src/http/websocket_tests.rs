//! WebSocket sessions from end to end: a local server written with `tungstenite` accepts the
//! application's connection, and the tests look at what the workspace and the history show.

use super::{
    Protocol, har, history,
    live::Down,
    stream_tests::{app_in, history_entry, until},
    websocket::{Close, Direction, Kind, State},
};
use crate::App;
use serde_json::Value;
use std::{
    fs,
    io::{self, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Duration,
};
use tungstenite::{
    Message, WebSocket, accept_hdr,
    handshake::server::{Request, Response},
    protocol::{CloseFrame, frame::coding::CloseCode},
};

/// What a server saw of one connection.
#[derive(Debug, Default)]
pub(super) struct Seen {
    /// The headers of the handshake.
    headers: Vec<(String, String)>,
    /// The text messages it received, in order.
    pub(super) messages: Vec<String>,
    /// The close frame it received, if any.
    close: Option<(u16, String)>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// A WebSocket server for one connection: `run` talks to the client, and the thread returns
/// what it saw.
#[expect(
    clippy::result_large_err,
    reason = "the callback's type is tungstenite's, and its error is a whole HTTP response"
)]
pub(super) fn serve<F>(run: F) -> (u16, JoinHandle<Seen>)
where
    F: FnOnce(&mut WebSocket<TcpStream>, &mut Seen) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("a connection");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("a timeout");
        let mut seen = Seen::default();
        let mut socket = accept_hdr(stream, |request: &Request, response: Response| {
            seen.headers = request
                .headers()
                .iter()
                .map(|(name, value)| {
                    (
                        name.to_string(),
                        value.to_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect();
            Ok(response)
        })
        .expect("a handshake");
        run(&mut socket, &mut seen);
        seen
    });
    (port, handle)
}

/// The next text message the client sent, which is noted in `seen`. Control frames are skipped.
fn next_text(socket: &mut WebSocket<TcpStream>, seen: &mut Seen) -> Option<String> {
    loop {
        match socket.read().ok()? {
            Message::Text(text) => {
                seen.messages.push(text.to_string());
                return Some(text.to_string());
            }
            Message::Close(frame) => {
                seen.close = frame.map(|frame| (u16::from(frame.code), frame.reason.to_string()));
                return None;
            }
            _ => {}
        }
    }
}

/// Reads until the client has closed, or the connection is over.
pub(super) fn until_closed(socket: &mut WebSocket<TcpStream>, seen: &mut Seen) {
    while next_text(socket, seen).is_some() {}
    let _ = socket.flush();
}

fn closing(code: u16, reason: &str) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: reason.into(),
    }))
}

/// A project with one `.http` file, and the private variables of its environment `dev`.
pub(super) fn project(file: &str, private: &str) -> io::Result<tempfile::TempDir> {
    let project = tempfile::tempdir()?;
    fs::write(project.path().join("chat.http"), file)?;
    if !private.is_empty() {
        fs::write(
            project.path().join(super::env::PRIVATE_FILE),
            format!("{{\"dev\": {private}}}"),
        )?;
    }
    Ok(project)
}

pub(super) fn rows(app: &App) -> Vec<(Direction, String)> {
    app.http.socket.as_ref().map_or_else(Vec::new, |view| {
        view.items
            .iter()
            .map(|item| (item.direction, item.preview.clone()))
            .collect()
    })
}

fn state_of(app: &App) -> Option<State> {
    app.http.socket.as_ref().map(|view| view.state.clone())
}

/// The messages of the session in the entry of the history: direction, opcode and data.
fn kept_messages(entry: &Value) -> Vec<(String, u64, String)> {
    entry["log"]["entries"][0]["_webSocketMessages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| {
            (
                message["type"].as_str().unwrap_or_default().to_owned(),
                message["opcode"].as_u64().unwrap_or_default(),
                message["data"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// The server of the three-message exchange. It answers only once it has read the second and
/// the third message, which the client sends one right after the other, and it closes the
/// connection itself.
fn chat_server(wait: mpsc::Receiver<()>) -> (u16, JoinHandle<Seen>) {
    serve(move |socket, seen| {
        assert_eq!(
            next_text(socket, seen).as_deref(),
            Some("{\"type\":\"hello\",\"user\":\"michal\"}")
        );
        // The client must not send the second message before it has heard from the server.
        wait.recv().expect("the test goes on");
        let say = |socket: &mut WebSocket<TcpStream>, text: &str| {
            socket.send(Message::text(text)).expect("a message");
        };
        say(socket, "{\"type\":\"welcome\",\"token\":\"tok-12345\"}");
        assert_eq!(
            next_text(socket, seen).as_deref(),
            Some("{\"type\":\"join\",\"room\":\"neruvik\"}")
        );
        assert_eq!(
            next_text(socket, seen).as_deref(),
            Some("{\"type\":\"message\",\"text\":\"grüße\"}")
        );
        say(socket, "{\"type\":\"joined\"}");
        say(socket, "{\"type\":\"ack\"}");
        socket.send(closing(1000, "done")).expect("close");
        until_closed(socket, seen);
    })
}

/// The rows the workspace shows for the exchange of [`chat_server`], then the close frame.
fn check_workspace(app: &App) {
    let shown = rows(app);
    let expected = [
        (Direction::Sent, "{\"type\":\"hello\",\"user\":\"michal\"}"),
        (
            Direction::Received,
            "{\"type\":\"welcome\",\"token\":\"tok-12345\"}",
        ),
        (Direction::Sent, "{\"type\":\"join\",\"room\":\"neruvik\"}"),
        (Direction::Sent, "{\"type\":\"message\",\"text\":\"grüße\"}"),
        (Direction::Received, "{\"type\":\"joined\"}"),
        (Direction::Received, "{\"type\":\"ack\"}"),
    ];
    assert_eq!(shown.len(), expected.len() + 1, "{shown:?}");
    for (row, (direction, text)) in shown.iter().zip(expected) {
        assert_eq!((row.0, row.1.as_str()), (direction, text));
    }
    // The server's close frame comes last.
    assert!(
        shown[6].1.contains("1000") && shown[6].1.contains("done"),
        "{shown:?}"
    );
    let view = app
        .http
        .socket
        .as_ref()
        .expect("the session stays on screen");
    let closed = Close {
        by_server: true,
        code: 1000,
        reason: "done".into(),
    };
    assert_eq!(view.state, State::Disconnected(closed));
    assert_eq!(view.messages, 6);
    assert_eq!(app.http.protocol, Protocol::WebSocket);
    assert!(app.http.live.is_none());
}

/// The entry of the history for the exchange of [`chat_server`]: one file, the handshake as
/// the request, every message in order, no secret, and it reads back as a request.
fn check_history(root: &Path, port: u16) -> io::Result<()> {
    let entry = history_entry(root);
    let first = &entry["log"]["entries"][0];
    assert_eq!(first["_neruvik"]["kind"], "websocket");
    assert_eq!(first["_neruvik"]["messages"], 6);
    assert_eq!(first["_neruvik"]["closeCode"], 1000);
    assert_eq!(first["_neruvik"]["closeReason"], "done");
    assert_eq!(first["response"]["status"], 101);
    assert_eq!(first["request"]["method"], "GET");
    let url = format!("ws://127.0.0.1:{port}/chat?room=1");
    assert_eq!(first["request"]["url"], url);
    let kept = kept_messages(&entry);
    let data: Vec<(&str, u64, &str)> = kept
        .iter()
        .map(|(kind, opcode, data)| (kind.as_str(), *opcode, data.as_str()))
        .collect();
    assert_eq!(
        data[..6],
        [
            ("send", 1, "{\"type\":\"hello\",\"user\":\"***\"}"),
            ("receive", 1, "{\"type\":\"welcome\",\"token\":\"***\"}"),
            ("send", 1, "{\"type\":\"join\",\"room\":\"neruvik\"}"),
            ("send", 1, "{\"type\":\"message\",\"text\":\"grüße\"}"),
            ("receive", 1, "{\"type\":\"joined\"}"),
            ("receive", 1, "{\"type\":\"ack\"}"),
        ]
    );
    assert!(
        data.iter().any(|(_, opcode, _)| *opcode == 8),
        "the close frame: {data:?}"
    );
    let files = har::files(&root.join(".neruvik/http/history"));
    let name = files[0]
        .parent()
        .and_then(|folder| folder.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    assert!(name.ends_with("-websocket"), "{name}");
    let text = fs::read_to_string(&files[0])?;
    assert!(
        !text.contains("tok-12345"),
        "a secret in the history: {text}"
    );

    let detail = history::read(&files[0]).expect("a HAR file");
    assert_eq!(detail.summary.label(), "WS");
    assert_eq!(detail.summary.messages, Some(6));
    assert_eq!(detail.messages.len(), data.len());
    let closed = Close {
        by_server: true,
        code: 1000,
        reason: "done".into(),
    };
    assert_eq!(detail.close, Some(closed));
    let written = detail.to_http();
    assert!(
        written.contains(&format!("\nWEBSOCKET {url}\n")),
        "{written}"
    );
    assert!(written.contains("Authorization: Bearer ***"), "{written}");
    assert!(written.contains("\n=== wait-for-server\n"), "{written}");
    assert!(
        !written.to_ascii_lowercase().contains("sec-websocket"),
        "{written}"
    );
    let body = written.split_once("\n\n").map_or("", |(_, body)| body);
    assert_eq!(
        super::websocket::messages(body).map(|messages| messages.len()),
        Ok(3)
    );
    Ok(())
}

#[test]
fn three_messages_with_a_wait_show_in_the_workspace_and_in_the_history() -> io::Result<()> {
    let (go, wait) = mpsc::channel::<()>();
    let (port, server) = chat_server(wait);
    let text = format!(
        "### Czat\nWEBSOCKET ws://127.0.0.1:{port}/chat?room=1\nAuthorization: Bearer {{{{token}}}}\n\n{{\"type\":\"hello\",\"user\":\"{{{{user}}}}\"}}\n=== wait-for-server\n{{\"type\":\"join\",\"room\":\"neruvik\"}}\n===\n{{\"type\":\"message\",\"text\":\"grüße\"}}\n"
    );
    let dir = project(&text, "{\"token\": \"tok-12345\", \"user\": \"michal\"}")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(1, Some("dev"), &ctx);

    // The first message is out, the second waits for the server.
    until(&mut app, &ctx, "the second message to wait", |app| {
        matches!(state_of(app), Some(State::Waiting(2, 3)))
    });
    let hello = "{\"type\":\"hello\",\"user\":\"michal\"}".to_owned();
    assert_eq!(rows(&app), [(Direction::Sent, hello)]);
    assert!(app.http.stream_open(), "the bar offers to close it");
    go.send(()).expect("the server goes on");

    until(&mut app, &ctx, "the session to end", |app| {
        app.http.job.is_none()
    });
    let seen = server.join().expect("the server");
    assert_eq!(seen.header("authorization"), Some("Bearer tok-12345"));
    assert_eq!(seen.messages.len(), 3, "{:?}", seen.messages);
    assert_eq!(seen.close.as_ref().map(|close| close.0), Some(1000));
    check_workspace(&app);
    check_history(dir.path(), port)
}

#[test]
fn a_wait_uses_a_message_the_server_sent_before_the_client_spoke() -> io::Result<()> {
    let (port, server) = serve(|socket, seen| {
        socket.send(Message::text("greeting")).expect("greeting");
        assert_eq!(next_text(socket, seen).as_deref(), Some("hi"));
        until_closed(socket, seen);
    });
    let dir = project(
        &format!("WEBSOCKET ws://127.0.0.1:{port}/\n\n=== wait-for-server\nhi\n"),
        "",
    )?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "both messages", |app| rows(app).len() == 2);
    assert_eq!(
        rows(&app),
        [
            (Direction::Received, "greeting".to_owned()),
            (Direction::Sent, "hi".to_owned())
        ]
    );
    app.stop_http_stream();
    until(&mut app, &ctx, "the close", |app| app.http.job.is_none());
    assert_eq!(server.join().expect("the server").messages, ["hi"]);
    Ok(())
}

#[test]
fn the_person_sends_a_message_and_closes_the_connection() -> io::Result<()> {
    let (port, server) = serve(|socket, seen| {
        while let Some(text) = next_text(socket, seen) {
            socket
                .send(Message::text(format!("echo {text}")))
                .expect("echo");
        }
        let _ = socket.flush();
    });
    let dir = project(&format!("WEBSOCKET ws://127.0.0.1:{port}/\n\nfirst\n"), "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the first echo", |app| rows(app).len() == 2);
    assert_eq!(state_of(&app), Some(State::Connected));

    // What is typed under the list goes out as one more message.
    app.http
        .live
        .as_ref()
        .expect("the session is live")
        .send(Down::Send("typed by hand".to_owned()));
    until(&mut app, &ctx, "the second echo", |app| {
        rows(app).len() == 4
    });
    let texts: Vec<String> = rows(&app).into_iter().map(|(_, text)| text).collect();
    assert_eq!(
        texts,
        ["first", "echo first", "typed by hand", "echo typed by hand"]
    );

    app.stop_http_stream();
    until(&mut app, &ctx, "the close", |app| app.http.job.is_none());
    let seen = server.join().expect("the server");
    assert_eq!(seen.messages, ["first", "typed by hand"]);
    assert_eq!(seen.close, Some((1000, String::new())));
    assert_eq!(
        state_of(&app),
        Some(State::Disconnected(Close {
            by_server: false,
            code: 1000,
            reason: String::new()
        }))
    );
    assert!(!app.http.stream_open());
    let entry = history_entry(dir.path());
    assert_eq!(entry["log"]["entries"][0]["_neruvik"]["closedBy"], "client");
    assert_eq!(entry["log"]["entries"][0]["_neruvik"]["messages"], 4);
    Ok(())
}

#[test]
fn a_connection_that_is_refused_is_an_error_state_and_stays_in_the_history() -> io::Result<()> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let dir = project(&format!("WEBSOCKET ws://127.0.0.1:{port}/chat\n\nhi\n"), "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the failure", |app| app.http.job.is_none());
    let Some(State::Failed(error)) = state_of(&app) else {
        panic!("not a connection error: {:?}", state_of(&app));
    };
    assert!(error.contains("connection refused"), "{error}");
    assert!(error.contains(&format!("127.0.0.1:{port}")), "{error}");
    assert!(
        app.http.result.contains("connection refused"),
        "{}",
        app.http.result
    );
    assert!(!app.http.stream_open());
    let entry = history_entry(dir.path());
    let first = &entry["log"]["entries"][0];
    assert_eq!(first["_neruvik"]["kind"], "websocket");
    assert_eq!(first["response"]["status"], 0);
    assert!(
        first["_error"]
            .as_str()
            .is_some_and(|e| e.contains("refused")),
        "{first}"
    );
    let files = har::files(&dir.path().join(".neruvik/http/history"));
    assert!(
        files[0]
            .parent()
            .is_some_and(|folder| folder.to_string_lossy().ends_with("-websocket"))
    );
    Ok(())
}

#[test]
fn a_server_that_answers_with_plain_http_is_not_a_websocket() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a connection");
        let mut buffer = [0_u8; 4096];
        let _ = stream.read(&mut buffer);
        let reply = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(reply.as_bytes()).expect("a reply");
    });
    let dir = project(&format!("WEBSOCKET ws://127.0.0.1:{port}/chat\n\nhi\n"), "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the refusal", |app| app.http.job.is_none());
    server.join().expect("the server");
    let Some(State::Failed(error)) = state_of(&app) else {
        panic!("not a connection error: {:?}", state_of(&app));
    };
    assert!(error.contains("403"), "{error}");
    Ok(())
}

#[test]
fn a_connection_that_breaks_is_a_session_that_ended_without_a_close_frame() -> io::Result<()> {
    let (port, server) = serve(|socket, seen| {
        assert_eq!(next_text(socket, seen).as_deref(), Some("hi"));
        socket.send(Message::text("one")).expect("one");
        // No close frame: the connection just goes away.
        let _ = socket.get_ref().shutdown(std::net::Shutdown::Both);
    });
    let dir = project(&format!("WEBSOCKET ws://127.0.0.1:{port}/\n\nhi\n"), "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the end", |app| app.http.job.is_none());
    server.join().expect("the server");
    let Some(State::Disconnected(close)) = state_of(&app) else {
        panic!("not a disconnected session: {:?}", state_of(&app));
    };
    assert_eq!(close.code, super::websocket::ABNORMAL);
    assert!(close.by_server);
    assert_eq!(rows(&app).len(), 2);
    let entry = history_entry(dir.path());
    assert_eq!(entry["log"]["entries"][0]["_neruvik"]["closeCode"], 1006);
    Ok(())
}

#[test]
fn binary_ping_pong_and_close_frames_are_reported_as_what_they_are() -> io::Result<()> {
    let (port, server) = serve(|socket, seen| {
        socket
            .send(Message::binary(vec![0_u8, 1, 2, 255]))
            .expect("binary");
        socket
            .send(Message::Ping(b"are you there".to_vec().into()))
            .expect("ping");
        socket.send(Message::text("text")).expect("text");
        socket.send(closing(4001, "custom")).expect("close");
        until_closed(socket, seen);
    });
    let dir = project(&format!("WEBSOCKET ws://127.0.0.1:{port}/\n\nhi\n"), "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the end", |app| app.http.job.is_none());
    server.join().expect("the server");
    let view = app.http.socket.as_ref().expect("the session");
    let kinds: Vec<(Direction, Kind)> = view.items.iter().map(|i| (i.direction, i.kind)).collect();
    assert!(
        kinds.starts_with(&[
            (Direction::Sent, Kind::Text),
            (Direction::Received, Kind::Binary),
            (Direction::Received, Kind::Ping),
            (Direction::Sent, Kind::Pong),
            (Direction::Received, Kind::Text),
        ]),
        "{kinds:?}"
    );
    let binary = &view.items[1];
    assert!(
        binary.preview.ends_with("00 01 02 ff"),
        "{}",
        binary.preview
    );
    assert_eq!(binary.size, 4);
    assert!(view.items[2].preview.contains("are you there"));
    assert!(
        matches!(&view.state, State::Disconnected(close) if close.code == 4001 && close.reason == "custom")
    );
    // Only the text and binary messages are counted.
    assert_eq!(view.messages, 3);

    let entry = history_entry(dir.path());
    let kept = kept_messages(&entry);
    assert_eq!((kept[1].1, kept[1].2.as_str()), (2, "AAEC/w=="), "{kept:?}");
    assert_eq!(kept[2].1, 9);
    assert!(
        kept.iter()
            .any(|(kind, opcode, _)| kind == "send" && *opcode == 10)
    );
    assert!(kept.iter().any(|(_, opcode, _)| *opcode == 8));
    Ok(())
}

#[test]
fn a_run_skips_a_websocket_request_and_goes_on() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let plain = TcpListener::bind("127.0.0.1:0")?;
    let second = plain.local_addr()?.port();
    let other = thread::spawn(move || {
        let (mut stream, _) = plain.accept().expect("a connection");
        let mut buffer = [0_u8; 4096];
        let _ = stream.read(&mut buffer);
        let reply = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        stream.write_all(reply.as_bytes()).expect("a reply");
    });
    let dir = project(
        &format!(
            "### Chat\nWEBSOCKET ws://127.0.0.1:{port}/chat\n\nhi\n\n### Plain\nGET http://127.0.0.1:{second}/plain\n"
        ),
        "",
    )?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.run_all_http(&ctx);
    until(&mut app, &ctx, "the run", |app| {
        app.http.job.is_none()
            && app
                .http
                .batch
                .as_ref()
                .is_some_and(super::runner::Batch::finished)
    });
    other.join().expect("the plain server");
    let batch = app.http.batch.as_ref().expect("results");
    assert_eq!(batch.rows.len(), 2, "{:?}", batch.rows);
    assert_eq!(batch.rows[0].state, super::runner::State::Skipped);
    assert_eq!(batch.rows[0].method, "WS");
    assert!(matches!(
        batch.rows[1].state,
        super::runner::State::Done { status: 200, .. }
    ));
    assert!(batch.skipped_live, "the list explains why");
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock),
        "nothing connected to the WebSocket server"
    );
    assert!(app.http.socket.is_none());
    Ok(())
}

#[test]
#[cfg(feature = "http-scripts")]
fn a_request_with_a_script_in_a_run_is_skipped_too_when_it_turns_out_to_be_a_websocket()
-> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let dir = project(
        &format!(
            "### Chat\n< {{% request.variables.set('who', 'me') %}}\nWEBSOCKET ws://127.0.0.1:{port}/chat\n\n{{{{who}}}}\n"
        ),
        "",
    )?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.run_all_http(&ctx);
    until(&mut app, &ctx, "the run", |app| {
        app.http.job.is_none()
            && app
                .http
                .batch
                .as_ref()
                .is_some_and(super::runner::Batch::finished)
    });
    let batch = app.http.batch.as_ref().expect("results");
    assert_eq!(
        batch.rows[0].state,
        super::runner::State::Skipped,
        "{:?}",
        batch.rows
    );
    assert!(batch.skipped_live);
    assert!(matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    Ok(())
}

#[test]
fn a_session_starts_again_from_the_same_request() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let server = thread::spawn(move || {
        let mut all = Vec::new();
        for _ in 0..2 {
            let (stream, _) = listener.accept().expect("a connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("a timeout");
            let mut socket = tungstenite::accept(stream).expect("a handshake");
            let mut seen = Seen::default();
            until_closed(&mut socket, &mut seen);
            all.extend(seen.messages);
        }
        all
    });
    let dir = project(&format!("WEBSOCKET ws://127.0.0.1:{port}/\n\nonce\n"), "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the first message", |app| {
        rows(app).len() == 1
    });
    app.stop_http_stream();
    until(&mut app, &ctx, "the close", |app| app.http.job.is_none());
    assert!(!app.http.stream_open());
    app.reconnect_http_socket(&ctx);
    until(&mut app, &ctx, "the second session", |app| {
        rows(app).len() == 1 && app.http.job.is_some()
    });
    app.stop_http_stream();
    until(&mut app, &ctx, "the second close", |app| {
        app.http.job.is_none()
    });
    assert_eq!(server.join().expect("the server"), ["once", "once"]);
    assert_eq!(
        har::files(&dir.path().join(".neruvik/http/history")).len(),
        2
    );
    Ok(())
}

#[test]
fn a_graphql_subscription_is_refused_as_unsupported() -> io::Result<()> {
    let dir = project(
        "GRAPHQL http://127.0.0.1:9/graphql\n\nsubscription { tick }\n",
        "",
    )?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the refusal", |app| app.http.job.is_none());
    let message = &app.http.result;
    assert!(message.contains("not supported"), "{message}");
    assert!(message.contains("graphql-transport-ws"), "{message}");
    assert!(!message.contains("WebSocket is missing"), "{message}");
    Ok(())
}

/// A WebSocket server over TLS that asks for a client certificate signed by the CA of `dir`.
/// Returns its port and, once it is done, whether the client presented a certificate.
fn tls_server(dir: &Path) -> (u16, JoinHandle<Option<bool>>) {
    use rustls::{
        RootCertStore, ServerConfig, ServerConnection, StreamOwned,
        crypto::ring,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
        server::WebPkiClientVerifier,
    };
    use std::sync::Arc;
    let read = |name: &str| fs::read(dir.join(name)).expect("a certificate file");
    let provider = Arc::new(ring::default_provider());
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(&read("ca.pem")) {
        roots.add(certificate.expect("a CA")).expect("a root");
    }
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
            .build()
            .expect("a verifier");
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&read("server.pem"))
        .collect::<Result<_, _>>()
        .expect("a chain");
    let key = PrivateKeyDer::from_pem_slice(&read("server.key")).expect("a key");
    let config = Arc::new(
        ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, key)
            .expect("a server certificate"),
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let handle = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("a connection");
        tcp.set_read_timeout(Some(Duration::from_secs(10)))
            .expect("a timeout");
        let connection = ServerConnection::new(config).expect("a connection");
        let stream = StreamOwned::new(connection, tcp);
        // A client that does not trust this server hangs up during the handshake.
        let mut socket = tungstenite::accept(stream).ok()?;
        let presented = socket.get_ref().conn.peer_certificates().is_some();
        if let Ok(Message::Text(text)) = socket.read() {
            socket
                .send(Message::text(format!("secure {text}")))
                .expect("a reply");
        }
        while socket.read().is_ok() {}
        Some(presented)
    });
    (port, handle)
}

#[test]
#[cfg(feature = "http-scripts")]
fn a_websocket_request_with_a_pre_request_script_is_built_in_the_thread_and_sent() -> io::Result<()>
{
    let (port, server) = serve(|socket, seen| {
        until_closed(socket, seen);
    });
    let dir = project(
        &format!(
            "< {{% request.variables.set('who', 'me') %}}\nWEBSOCKET ws://127.0.0.1:{port}/\n\nhi {{{{who}}}}\n"
        ),
        "",
    )?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(1, None, &ctx);
    until(&mut app, &ctx, "the message", |app| rows(app).len() == 1);
    assert_eq!(rows(&app), [(Direction::Sent, "hi me".to_owned())]);
    app.stop_http_stream();
    until(&mut app, &ctx, "the close", |app| app.http.job.is_none());
    assert_eq!(server.join().expect("the server").messages, ["hi me"]);
    // The script that ran is listed with the session, so its tab shows once it is over.
    assert!(app.http.has_tabs(), "{:?}", app.http.scripts.len());
    Ok(())
}

#[test]
#[expect(
    clippy::result_large_err,
    reason = "the callback's type is tungstenite's, and its error is a whole HTTP response"
)]
fn the_cookies_of_the_jar_go_with_the_handshake_and_the_ones_it_answers_with_are_kept()
-> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let server = thread::spawn(move || {
        let mut cookies = Vec::new();
        for _ in 0..2 {
            let (stream, _) = listener.accept().expect("a connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("a timeout");
            let mut socket = accept_hdr(stream, |request: &Request, mut response: Response| {
                let sent = request.headers().get("cookie");
                cookies.push(
                    sent.and_then(|value| value.to_str().ok())
                        .map(str::to_owned),
                );
                response.headers_mut().append(
                    "set-cookie",
                    "sid=from-the-101; Path=/".parse().expect("a header"),
                );
                Ok(response)
            })
            .expect("a handshake");
            let mut seen = Seen::default();
            until_closed(&mut socket, &mut seen);
        }
        cookies
    });
    let dir = project(&format!("WEBSOCKET ws://127.0.0.1:{port}/\n\nhi\n"), "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    for _ in 0..2 {
        app.start_http(0, None, &ctx);
        until(&mut app, &ctx, "the message", |app| rows(app).len() == 1);
        app.stop_http_stream();
        until(&mut app, &ctx, "the close", |app| app.http.job.is_none());
    }
    let cookies = server.join().expect("the server");
    assert_eq!(cookies, [None, Some("sid=from-the-101".to_owned())]);
    Ok(())
}

#[test]
#[ignore = "needs the openssl command"]
fn wss_uses_the_certificate_settings_of_the_environment() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    // The server's files are made once, in the project that the client reads its own from.
    let (port, server) = {
        let certs = dir.path().join("certs");
        fs::create_dir(&certs)?;
        super::test_certificates::certificates(&certs);
        tls_server(&certs)
    };
    let client = "\"clientCertificate\": \"certs/client.pem\", \"clientCertificateKey\": \"certs/client.key\"";
    fs::write(
        dir.path().join("chat.http"),
        format!("WEBSOCKET wss://127.0.0.1:{port}/chat\n\nhello\n"),
    )?;
    fs::write(
        dir.path().join(super::env::PRIVATE_FILE),
        format!(
            "{{\"dev\": {{\"SSLConfiguration\": {{\"verifyHostCertificate\": false, {client}}}}}, \"strict\": {{\"SSLConfiguration\": {{{client}}}}}}}"
        ),
    )?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");

    // With the host's certificate trusted by the environment, the session works and the
    // server sees the client's certificate.
    app.start_http(0, Some("dev"), &ctx);
    until(&mut app, &ctx, "the secure reply", |app| {
        rows(app).len() == 2
    });
    assert_eq!(
        rows(&app),
        [
            (Direction::Sent, "hello".to_owned()),
            (Direction::Received, "secure hello".to_owned())
        ]
    );
    app.stop_http_stream();
    until(&mut app, &ctx, "the close", |app| app.http.job.is_none());
    assert_eq!(server.join().expect("the server"), Some(true));
    let entry = history_entry(dir.path());
    assert_eq!(
        entry["log"]["entries"][0]["request"]["url"]
            .as_str()
            .map(|u| u.starts_with("wss://")),
        Some(true)
    );
    Ok(())
}

#[test]
#[ignore = "needs the openssl command"]
fn wss_refuses_a_host_whose_certificate_the_client_does_not_trust() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let certs = dir.path().join("certs");
    fs::create_dir(&certs)?;
    super::test_certificates::certificates(&certs);
    let (port, server) = tls_server(&certs);
    fs::write(
        dir.path().join("chat.http"),
        format!("WEBSOCKET wss://127.0.0.1:{port}/chat\n\nhello\n"),
    )?;
    let client = "\"clientCertificate\": \"certs/client.pem\", \"clientCertificateKey\": \"certs/client.key\"";
    fs::write(
        dir.path().join(super::env::PRIVATE_FILE),
        format!("{{\"strict\": {{\"SSLConfiguration\": {{{client}}}}}}}"),
    )?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.start_http(0, Some("strict"), &ctx);
    until(&mut app, &ctx, "the refusal", |app| app.http.job.is_none());
    let Some(State::Failed(error)) = state_of(&app) else {
        panic!("not a connection error: {:?}", state_of(&app));
    };
    assert!(
        error.to_ascii_lowercase().contains("certificate"),
        "{error}"
    );
    assert_eq!(server.join().expect("the server"), None);
    Ok(())
}

#[test]
fn a_proxy_that_websocket_cannot_use_is_reported_and_not_skipped() -> io::Result<()> {
    let dir = project("WEBSOCKET ws://chat.test/chat\n\nhi\n", "")?;
    let (mut app, ctx) = app_in(dir.path(), "chat.http");
    app.preferences.http.proxy_mode = super::network::ProxyMode::Manual;
    app.preferences.http.proxy_host = "socks5://proxy.test:1080".to_owned();
    app.start_http(0, None, &ctx);
    until(&mut app, &ctx, "the refusal", |app| app.http.job.is_none());
    let Some(State::Failed(error)) = state_of(&app) else {
        panic!("not a connection error: {:?}", state_of(&app));
    };
    assert!(error.contains("socks5://proxy.test:1080"), "{error}");
    assert!(error.contains("only http:// proxies"), "{error}");
    Ok(())
}
