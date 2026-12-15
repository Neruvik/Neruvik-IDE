//! The thread of a WebSocket session: connects, sends the messages of the request (some of
//! them after the server has spoken), passes on what the person types, reads what the server
//! sends, and tells the interface about every step.
//!
//! The socket has a short read timeout, so one loop reads, looks at what the interface asked
//! for, and sends, without a second thread. Tungstenite queues the pong that answers a ping
//! and writes it at the next read, which is why the loop keeps reading.

use super::{
    har,
    live::{Closing, Down, Link, Reason, Up},
    runner::Meta,
    send::{Response, Transport},
    syntax::{Protocol, Request},
    ui::{Outcome, Stage, failure},
    websocket::{self, ABNORMAL, Close, Direction, Event, Kind, Message, Outgoing, Transcript},
    ws_connect::{self, Stream, io_text},
};
use std::{
    collections::VecDeque,
    path::Path,
    time::{Duration, Instant},
};
use tungstenite::{
    Error as WsError, Message as Frame, WebSocket,
    protocol::{CloseFrame, frame::coding::CloseCode},
};

/// How long the loop waits on the socket before it looks at the interface again.
pub(super) const POLL: Duration = Duration::from_millis(100);

/// How long the person's close waits for the server's close frame.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// What the session knows while it runs.
struct Talk<'a> {
    link: &'a Link,
    socket: WebSocket<Stream>,
    transcript: Transcript,
    /// The messages of the request that are not sent yet, each with its place.
    pending: VecDeque<(usize, Outgoing)>,
    total: usize,
    /// Messages of the server that no wait has used yet.
    credits: usize,
    waiting: bool,
    /// Text and binary messages, in both directions.
    messages: usize,
    bytes: u64,
}

/// How the loop ends.
struct Ended {
    reason: Reason,
    close: Close,
}

fn is_idle(error: &WsError) -> bool {
    matches!(
        error,
        WsError::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
    )
}

/// The text of an error of the socket.
fn error_text(error: &WsError) -> String {
    match error {
        WsError::Io(io) => io_text(io),
        WsError::Protocol(protocol) => protocol.to_string(),
        other => other.to_string(),
    }
}

impl<'a> Talk<'a> {
    fn new(link: &'a Link, socket: WebSocket<Stream>, script: Vec<Outgoing>) -> Self {
        let total = script.len();
        Self {
            link,
            socket,
            transcript: Transcript::default(),
            pending: script
                .into_iter()
                .enumerate()
                .map(|(n, m)| (n + 1, m))
                .collect(),
            total,
            credits: 0,
            waiting: false,
            messages: 0,
            bytes: 0,
        }
    }

    /// Tells the interface about a message and keeps it for the history.
    fn record(&mut self, message: Message) {
        if matches!(message.kind, Kind::Text | Kind::Binary) {
            self.messages += 1;
            if message.direction == Direction::Received {
                self.credits += 1;
            }
        }
        self.bytes += message.size as u64;
        self.link.emit(Up::Socket(Event::Message(message.item())));
        self.transcript.push(message);
    }

    fn send_text(&mut self, text: String) -> Result<(), WsError> {
        let data = text.clone().into_bytes();
        self.socket.send(Frame::text(text))?;
        self.record(Message::new(Direction::Sent, Kind::Text, data));
        Ok(())
    }

    /// Sends the messages of the request up to the first one that waits for the server.
    fn run_script(&mut self) -> Result<(), WsError> {
        while let Some((position, message)) = self.pending.front().cloned() {
            if message.wait {
                if self.credits == 0 {
                    if !self.waiting {
                        self.waiting = true;
                        let wait = Event::Waiting(Some((position, self.total)));
                        self.link.emit(Up::Socket(wait));
                    }
                    return Ok(());
                }
                self.credits -= 1;
            }
            if self.waiting {
                self.waiting = false;
                self.link.emit(Up::Socket(Event::Waiting(None)));
            }
            self.pending.pop_front();
            self.send_text(message.text)?;
        }
        Ok(())
    }

    /// Takes in one frame the server sent. Returns how the server closed when it was a close
    /// frame.
    fn receive(&mut self, frame: Frame) -> Option<Close> {
        match frame {
            Frame::Text(text) => {
                self.record(Message::new(
                    Direction::Received,
                    Kind::Text,
                    text.as_str().as_bytes().to_vec(),
                ));
            }
            Frame::Binary(data) => {
                self.record(Message::new(
                    Direction::Received,
                    Kind::Binary,
                    data.to_vec(),
                ));
            }
            Frame::Ping(data) => {
                self.record(Message::new(Direction::Received, Kind::Ping, data.to_vec()));
                // The library answers; the row says so.
                self.record(Message::new(Direction::Sent, Kind::Pong, data.to_vec()));
            }
            Frame::Pong(data) => {
                self.record(Message::new(Direction::Received, Kind::Pong, data.to_vec()));
            }
            Frame::Close(frame) => {
                let (code, reason) = frame.as_ref().map_or((1005, String::new()), |frame| {
                    (u16::from(frame.code), frame.reason.as_str().to_owned())
                });
                self.record(Message::close(Direction::Received, code, &reason));
                return Some(Close {
                    by_server: true,
                    code,
                    reason,
                });
            }
            Frame::Frame(_) => {}
        }
        None
    }

    /// Reads on after a close frame, until the connection is over or `CLOSE_WAIT` has passed.
    fn finish_closing(&mut self) {
        let until = Instant::now() + CLOSE_WAIT;
        while Instant::now() < until {
            match self.socket.read() {
                Ok(frame) => {
                    self.receive(frame);
                }
                Err(error) if is_idle(&error) => {}
                Err(_) => return,
            }
        }
    }

    /// The person closes the connection: a close frame, and a moment for the server's answer.
    fn close_by_person(&mut self) -> Ended {
        let frame = CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        };
        if self.socket.close(Some(frame)).is_ok() {
            self.record(Message::close(Direction::Sent, 1000, ""));
            self.finish_closing();
        }
        Ended {
            reason: Reason::Stopped,
            close: Close {
                by_server: false,
                code: 1000,
                reason: String::new(),
            },
        }
    }

    fn broken(error: &WsError) -> Ended {
        let text = error_text(error);
        Ended {
            reason: Reason::Failed(text.clone()),
            close: Close {
                by_server: true,
                code: ABNORMAL,
                reason: text,
            },
        }
    }

    /// Reads, sends and listens to the interface until something ends the session.
    fn converse(&mut self) -> Ended {
        loop {
            while let Some(down) = self.link.next_down() {
                match down {
                    Down::Stop => return self.close_by_person(),
                    Down::Send(text) => {
                        if let Err(error) = self.send_text(text) {
                            return Self::broken(&error);
                        }
                    }
                }
            }
            if let Err(error) = self.run_script() {
                return Self::broken(&error);
            }
            match self.socket.read() {
                Ok(frame) => {
                    if let Some(close) = self.receive(frame) {
                        self.finish_closing();
                        return Self::closed_by_server(Some(close));
                    }
                }
                Err(error) if is_idle(&error) => {}
                Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                    return Self::closed_by_server(None);
                }
                Err(error) => return Self::broken(&error),
            }
        }
    }

    /// The server closed: with the close frame it sent, or, with none, code 1005.
    fn closed_by_server(close: Option<Close>) -> Ended {
        Ended {
            reason: Reason::Server,
            close: close.unwrap_or(Close {
                by_server: true,
                code: 1005,
                reason: String::new(),
            }),
        }
    }
}

/// What a followed session left behind.
struct Followed {
    /// The answer to the handshake, when the connection was made.
    head: Option<Response>,
    transcript: Transcript,
    closing: Closing,
    notes: Vec<String>,
}

/// Connects and talks until the session ends. Reports on `link` as it goes, and says at the end
/// how it ended.
fn follow(link: &Link, request: &Request, transport: &Transport) -> Followed {
    let followed = converse(link, request, transport);
    link.emit(Up::Closed(followed.closing.clone()));
    followed
}

fn converse(link: &Link, request: &Request, transport: &Transport) -> Followed {
    link.emit(Up::Socket(Event::Connecting(request.url.clone())));
    let failed = |error: String| Followed {
        head: None,
        transcript: Transcript::default(),
        closing: Closing {
            reason: Reason::Failed(error),
            events: 0,
            bytes: 0,
            elapsed_ms: 0,
            close: None,
        },
        notes: Vec::new(),
    };
    let script = match websocket::messages(&request.body_text()) {
        Ok(script) => script,
        Err(error) => return failed(error),
    };
    let connected = match ws_connect::connect(request, transport) {
        Ok(connected) => connected,
        Err(error) => return failed(error),
    };
    let ws_connect::Connected {
        mut socket,
        head,
        notes,
    } = connected;
    // From here on the socket wakes up often, so that the loop can look at the interface.
    // A failure to set it is not worth a session: the loop then waits on the server only.
    let _ = socket.get_mut().tcp().set_read_timeout(Some(POLL));
    link.emit(Up::Opened(head.clone()));
    let started = Instant::now();
    let mut talk = Talk::new(link, socket, script);
    let ended = talk.converse();
    let closing = Closing {
        reason: ended.reason,
        events: talk.messages,
        bytes: talk.bytes,
        elapsed_ms: started.elapsed().as_millis(),
        close: Some(ended.close),
    };
    Followed {
        head: Some(head),
        transcript: talk.transcript,
        closing,
        notes,
    }
}

/// What a WebSocket request does that an ordinary one does not, said out loud: the parts of
/// the request that have no meaning for a session and were left out.
fn unsupported(request: &Request, stage: &Stage) -> Vec<String> {
    let mut notes = Vec::new();
    if request.digest.is_some() {
        notes.push(t!("http.ws.no_digest").into_owned());
    }
    if !request.captures.is_empty() {
        notes.push(t!("http.ws.no_capture").into_owned());
    }
    if request.save.is_some() {
        notes.push(t!("http.ws.no_save").into_owned());
    }
    if !stage.post.is_empty() {
        notes.push(t!("http.ws.no_handlers").into_owned());
    }
    notes
}

/// Sends a `WEBSOCKET` request: follows the session on the stage's link until it ends, and
/// keeps it in the history as one entry. Without a link, as in a run of several requests, the
/// session is not started at all and the request is reported as skipped.
pub(super) fn run(
    request: &Request,
    root: &Path,
    transport: &Transport,
    limit: super::har::Retention,
    stage: Stage,
) -> Outcome {
    let meta = Meta {
        method: request.method.clone(),
        url: request.url.clone(),
        protocol: Protocol::WebSocket,
        ..Meta::default()
    };
    let mut notes = unsupported(request, &stage);
    let Some(link) = stage.live.as_ref() else {
        return Outcome {
            result: Ok(String::new()),
            captured: Vec::new(),
            notes: vec![t!("http.ws.skipped").into_owned()],
            meta: Meta {
                skipped: true,
                ..meta
            },
            effects: stage.effects,
            refused: false,
            history: None,
            body: None,
        };
    };
    let followed = follow(link, request, transport);
    let Some(head) = followed.head.clone() else {
        let Reason::Failed(error) = followed.closing.reason else {
            return failure(request, String::new(), root, limit, (meta, stage.effects));
        };
        return failure(request, error, root, limit, (meta, stage.effects));
    };
    notes.extend(followed.notes);
    if followed.transcript.dropped > 0 {
        notes.push(t!("http.ws.truncated", messages = followed.transcript.dropped).into_owned());
    }
    if followed.transcript.truncated > 0 {
        notes.push(t!("http.ws.cut", messages = followed.transcript.truncated).into_owned());
    }
    if let Reason::Failed(error) = &followed.closing.reason {
        notes.push(t!("http.ws.failed", error = error).into_owned());
    }
    let facts = har::SocketFacts {
        messages: followed.closing.events,
        duration_ms: followed.closing.elapsed_ms,
        close: followed.closing.close.clone(),
        dropped: followed.transcript.dropped,
        truncated: followed.transcript.truncated,
    };
    let mut history = None;
    if !request.directives.no_log {
        let folder = root.join(neruvik::DATA_DIR).join(har::HISTORY_DIR);
        match har::save_websocket(&folder, request, &head, &followed.transcript, &facts, limit) {
            Ok(path) => {
                let path = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                notes.push(t!("http.history.saved", path = path.display()).into_owned());
                history = Some(path);
            }
            Err(error) => notes.push(t!("http.history.failed", error = error).into_owned()),
        }
    }
    let elapsed = head.elapsed_ms + followed.closing.elapsed_ms;
    Outcome {
        result: Ok(head.display()),
        captured: Vec::new(),
        notes,
        meta: Meta {
            status: Some(head.status),
            elapsed_ms: elapsed,
            ..meta
        },
        effects: stage.effects,
        refused: false,
        history,
        body: None,
    }
}
