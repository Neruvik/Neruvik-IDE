//! WebSocket sessions, apart from the network: the messages a request holds, the messages a
//! session saw, and what the interface and the history keep of them.
//!
//! A request body is a list of messages separated by `===`. A separator written as
//! `=== wait-for-server` makes the message after it wait until the server has sent a message
//! that no earlier wait has used. The interface keeps [`Item`]s, which are one line each and
//! bounded in number; the history keeps [`Message`]s, whole but bounded in bytes.
//!
//! Nothing here touches the editor or the network, so the module can move into a plugin.

use super::live::{Closing, Reason, Up};
use base64::Engine as _;
use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime},
};

/// The word that starts a WebSocket request: `WEBSOCKET ws://host/path`.
pub(super) const WEBSOCKET: &str = "WEBSOCKET";

/// The line that ends one message and starts the next.
pub const SEPARATOR: &str = "===";

/// What follows [`SEPARATOR`] to make the next message wait for the server.
pub const WAIT: &str = "wait-for-server";

/// The most items the view keeps; older ones are dropped and counted.
pub const MAX_ITEMS: usize = 5_000;

/// The most bytes of payloads the history keeps; older messages are dropped and counted.
pub const MAX_TRANSCRIPT: usize = 2 * 1024 * 1024;

/// The most bytes of one payload the history keeps; the rest is cut and counted.
pub const MAX_PAYLOAD: usize = 256 * 1024;

/// The largest message the client accepts; a larger one closes the connection.
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// How many characters of a message a row shows.
const PREVIEW_CHARS: usize = 400;

/// How many bytes of a binary message a row shows as hex.
const PREVIEW_BYTES: usize = 32;

/// One message of a request, and whether it waits for the server first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub wait: bool,
    pub text: String,
}

/// The messages of a request body.
///
/// # Errors
///
/// Fails when there is no message, when a separator carries an instruction other than
/// `wait-for-server`, or when `wait-for-server` has no message after it.
pub fn messages(body: &str) -> Result<Vec<Outgoing>, String> {
    let mut found = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut wait = false;
    for line in body.lines() {
        let Some(rest) = line.trim().strip_prefix(SEPARATOR) else {
            lines.push(line);
            continue;
        };
        let rest = rest.trim();
        if !rest.is_empty() && !rest.eq_ignore_ascii_case(WAIT) {
            return Err(t!("http.ws.separator", text = rest, wait = WAIT).into_owned());
        }
        let waits = !rest.is_empty();
        match message_text(&lines) {
            Some(text) => {
                found.push(Outgoing { wait, text });
                wait = waits;
            }
            None => wait |= waits,
        }
        lines.clear();
    }
    match message_text(&lines) {
        Some(text) => found.push(Outgoing { wait, text }),
        None if wait => return Err(t!("http.ws.wait_without_message", wait = WAIT).into_owned()),
        None => {}
    }
    if found.is_empty() {
        return Err(t!("http.ws.no_messages").into_owned());
    }
    Ok(found)
}

/// The lines of a message without the blank lines around them, or none when nothing is left.
fn message_text(lines: &[&str]) -> Option<String> {
    let first = lines.iter().position(|line| !line.trim().is_empty())?;
    let last = lines.iter().rposition(|line| !line.trim().is_empty())?;
    Some(lines[first..=last].join("\n"))
}

/// The messages as a request body: the inverse of [`messages`].
pub fn body(messages: &[Outgoing]) -> String {
    let mut text = String::new();
    for (index, message) in messages.iter().enumerate() {
        if message.wait {
            text.push_str(&format!("{SEPARATOR} {WAIT}\n"));
        } else if index > 0 {
            text.push_str(SEPARATOR);
            text.push('\n');
        }
        text.push_str(&message.text);
        text.push('\n');
    }
    text
}

/// Which way a message went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
}

impl Direction {
    /// The word the HAR extension uses.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sent => "send",
            Self::Received => "receive",
        }
    }
}

/// What a frame is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Binary,
    Ping,
    Pong,
    Close,
}

impl Kind {
    /// The opcode of the frame, as the HAR extension keeps it.
    pub const fn opcode(self) -> u8 {
        match self {
            Self::Text => 1,
            Self::Binary => 2,
            Self::Close => 8,
            Self::Ping => 9,
            Self::Pong => 10,
        }
    }

    pub const fn from_opcode(opcode: u64) -> Option<Self> {
        match opcode {
            1 => Some(Self::Text),
            2 => Some(Self::Binary),
            8 => Some(Self::Close),
            9 => Some(Self::Ping),
            10 => Some(Self::Pong),
            _ => None,
        }
    }
}

/// A message with its whole payload, as the history keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub at: SystemTime,
    pub direction: Direction,
    pub kind: Kind,
    /// The payload: UTF-8 for a text message, bytes for the rest. A close frame holds its
    /// code (two bytes, big endian) and its reason.
    pub data: Vec<u8>,
    /// How long the payload was before it was cut to [`MAX_PAYLOAD`].
    pub size: usize,
}

impl Message {
    pub fn new(direction: Direction, kind: Kind, data: Vec<u8>) -> Self {
        Self {
            at: SystemTime::now(),
            direction,
            kind,
            size: data.len(),
            data,
        }
    }

    /// A close frame: the code and the reason.
    pub fn close(direction: Direction, code: u16, reason: &str) -> Self {
        let mut data = code.to_be_bytes().to_vec();
        data.extend_from_slice(reason.as_bytes());
        Self::new(direction, Kind::Close, data)
    }

    /// The code and the reason of a close frame.
    pub fn close_parts(&self) -> Option<(u16, String)> {
        let (code, reason) = self.data.split_first_chunk::<2>()?;
        Some((
            u16::from_be_bytes(*code),
            String::from_utf8_lossy(reason).into_owned(),
        ))
    }

    /// The payload as a HAR entry keeps it: text as it is, everything else in base64.
    pub fn har_data(&self) -> String {
        match self.kind {
            Kind::Text => String::from_utf8_lossy(&self.data).into_owned(),
            _ => base64::engine::general_purpose::STANDARD.encode(&self.data),
        }
    }

    /// The message as a row of the view.
    pub fn item(&self) -> Item {
        Item {
            at: self.at,
            direction: self.direction,
            kind: self.kind,
            preview: self.preview(),
            size: self.size,
        }
    }

    /// What the row shows of the payload: one line of text, hex for binary data.
    fn preview(&self) -> String {
        match self.kind {
            Kind::Text => one_line(&String::from_utf8_lossy(&self.data)),
            Kind::Binary => hex_preview(&self.data),
            Kind::Ping | Kind::Pong => {
                let name = if self.kind == Kind::Ping {
                    t!("http.ws.ping")
                } else {
                    t!("http.ws.pong")
                };
                let payload = one_line(&String::from_utf8_lossy(&self.data));
                if payload.is_empty() {
                    name.into_owned()
                } else {
                    format!("{name} · {payload}")
                }
            }
            Kind::Close => match self.close_parts() {
                Some((code, reason)) if !reason.is_empty() => {
                    t!("http.ws.close_with", code = code, reason = reason).into_owned()
                }
                Some((code, _)) => t!("http.ws.close_code", code = code).into_owned(),
                None => t!("http.ws.close_plain").into_owned(),
            },
        }
    }
}

/// `a\nb` as `a⏎b`, and a very long text cut with an ellipsis.
pub fn one_line(text: &str) -> String {
    let mut line: String = text
        .chars()
        .take(PREVIEW_CHARS)
        .map(|c| if c == '\n' || c == '\r' { '⏎' } else { c })
        .collect();
    if text.chars().nth(PREVIEW_CHARS).is_some() {
        line.push('…');
    }
    line
}

/// The first bytes of a binary payload as hex, after a note that it is binary.
pub fn hex_preview(data: &[u8]) -> String {
    let hex: Vec<String> = data
        .iter()
        .take(PREVIEW_BYTES)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let more = if data.len() > PREVIEW_BYTES {
        " …"
    } else {
        ""
    };
    format!("{} {}{more}", t!("http.ws.binary"), hex.join(" "))
}

/// A message as a row of the view shows it: one line, and a size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub at: SystemTime,
    pub direction: Direction,
    pub kind: Kind,
    pub preview: String,
    pub size: usize,
}

/// `34 B`, `4.1 KB`, `1.5 MB`.
pub fn size_text(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// The messages of a session, as the history keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transcript {
    messages: VecDeque<Message>,
    bytes: usize,
    /// How many of the oldest messages were dropped to stay within [`MAX_TRANSCRIPT`].
    pub dropped: usize,
    /// How many payloads were cut to [`MAX_PAYLOAD`].
    pub truncated: usize,
}

impl Transcript {
    pub fn push(&mut self, mut message: Message) {
        if message.data.len() > MAX_PAYLOAD {
            let mut end = MAX_PAYLOAD;
            if message.kind == Kind::Text {
                while end > 0 && std::str::from_utf8(&message.data[..end]).is_err() {
                    end -= 1;
                }
            }
            message.data.truncate(end);
            self.truncated += 1;
        }
        self.bytes += message.data.len();
        self.messages.push_back(message);
        while self.bytes > MAX_TRANSCRIPT {
            let Some(old) = self.messages.pop_front() else {
                break;
            };
            self.bytes -= old.data.len();
            self.dropped += 1;
        }
    }

    pub fn messages(&self) -> impl Iterator<Item = &Message> {
        self.messages.iter()
    }
}

/// How a session closed: who closed it, and the code and the reason of the close frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Close {
    /// Whether the server closed it.
    pub by_server: bool,
    /// 1005 when the frame had no code, 1006 when the connection broke without one.
    pub code: u16,
    pub reason: String,
}

/// The close code for a connection that ended without a close frame.
pub const ABNORMAL: u16 = 1006;

/// What the thread of a session tells the interface besides what every session says.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The thread started to connect to this address.
    Connecting(String),
    /// A message was sent or received.
    Message(Item),
    /// A scripted message is waiting for the server (its place among the messages, and how
    /// many there are), or no longer is.
    Waiting(Option<(usize, usize)>),
}

/// Where a session is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    /// Connected; message `.0` of `.1` waits for the server.
    Waiting(usize, usize),
    Disconnected(Close),
    /// The connection could not be made.
    Failed(String),
}

/// What the interface knows of a session: kept to draw it, bounded in size.
pub struct View {
    pub url: String,
    /// The server's answer to the handshake, once it came.
    pub response: Option<super::send::Response>,
    /// The newest [`MAX_ITEMS`] messages.
    pub items: VecDeque<Item>,
    /// Every row of the session, also the ones dropped from `items`.
    pub count: usize,
    /// The text and binary messages of the session, which the status row counts.
    pub messages: usize,
    pub state: State,
    pub started: Instant,
    /// How long the session lasted, once it is over.
    pub elapsed: Option<Duration>,
    pub notes: Vec<String>,
    /// The text of the field below the list.
    pub draft: String,
}

impl View {
    pub fn new(url: String) -> Self {
        Self {
            url,
            response: None,
            items: VecDeque::new(),
            count: 0,
            messages: 0,
            state: State::Connecting,
            started: Instant::now(),
            elapsed: None,
            notes: Vec::new(),
            draft: String::new(),
        }
    }

    /// Takes in what the thread of the session said.
    pub fn apply(&mut self, message: Up) {
        match message {
            Up::Socket(Event::Connecting(url)) => self.url = url,
            Up::Socket(Event::Message(item)) => self.add(item),
            Up::Socket(Event::Waiting(place)) if self.is_open() => {
                self.state = match place {
                    Some((position, total)) => State::Waiting(position, total),
                    None => State::Connected,
                };
            }
            Up::Socket(Event::Waiting(_)) | Up::Data { .. } => {}
            Up::Opened(response) => {
                self.response = Some(response);
                self.state = State::Connected;
                // The clock counts the connection, not the wait for it.
                self.started = Instant::now();
            }
            Up::Closed(closing) => self.close(closing),
        }
    }

    fn close(&mut self, closing: Closing) {
        self.elapsed = Some(Duration::from_millis(
            u64::try_from(closing.elapsed_ms).unwrap_or(u64::MAX),
        ));
        self.messages = closing.events;
        self.state = match (closing.reason, closing.close) {
            (Reason::Failed(error), None) => State::Failed(error),
            (_, Some(close)) => State::Disconnected(close),
            (reason, None) => State::Disconnected(Close {
                by_server: reason == Reason::Server,
                code: ABNORMAL,
                reason: String::new(),
            }),
        };
    }

    pub fn add(&mut self, item: Item) {
        if matches!(item.kind, Kind::Text | Kind::Binary) {
            self.messages += 1;
        }
        self.count += 1;
        self.items.push_back(item);
        while self.items.len() > MAX_ITEMS {
            self.items.pop_front();
        }
    }

    /// How many messages were dropped from `items` to stay within the limit.
    pub fn dropped(&self) -> usize {
        self.count.saturating_sub(self.items.len())
    }

    /// Whether the connection is up, so that a message can be sent.
    pub fn is_open(&self) -> bool {
        matches!(self.state, State::Connected | State::Waiting(..))
    }

    /// Whether the session is still going, connecting or connected.
    pub fn is_live(&self) -> bool {
        self.is_open() || self.state == State::Connecting
    }

    /// How long the session has lasted, or lasted in all.
    pub fn duration(&self) -> Duration {
        self.elapsed.unwrap_or_else(|| self.started.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(found: &[Outgoing]) -> Vec<(bool, &str)> {
        found
            .iter()
            .map(|message| (message.wait, message.text.as_str()))
            .collect()
    }

    #[test]
    fn messages_are_separated_by_three_equal_signs_and_one_can_wait() {
        let body = "{\"type\": \"hello\"}\n=== wait-for-server\n{\"type\": \"join\",\n  \"room\": 1}\n===\n\nbye\n\n";
        let found = messages(body).expect("messages");
        assert_eq!(
            texts(&found),
            [
                (false, "{\"type\": \"hello\"}"),
                (true, "{\"type\": \"join\",\n  \"room\": 1}"),
                (false, "bye"),
            ]
        );
        assert_eq!(messages(&super::body(&found)), Ok(found));
    }

    #[test]
    fn a_session_may_start_by_waiting_for_the_server() {
        let found = messages("=== wait-for-server\nhi\n").expect("messages");
        assert_eq!(texts(&found), [(true, "hi")]);
        let twice = messages("hi\n=== wait-for-server\n===\nthere").expect("messages");
        assert_eq!(texts(&twice), [(false, "hi"), (true, "there")]);
        assert_eq!(messages(&body(&found)), Ok(found));
    }

    #[test]
    fn a_request_with_nothing_to_send_or_a_wait_with_nothing_after_it_is_an_error() {
        for empty in ["", "\n\n", "===\n===\n"] {
            let error = messages(empty).unwrap_err();
            assert!(error.contains("message"), "{error}");
        }
        let error = messages("hi\n=== wait-for-server\n").unwrap_err();
        assert!(error.contains("wait-for-server"), "{error}");
        let error = messages("hi\n=== later\nthere").unwrap_err();
        assert!(error.contains("later"), "{error}");
    }

    #[test]
    fn a_message_of_the_session_becomes_a_one_line_row() {
        let text = Message::new(Direction::Sent, Kind::Text, b"{\"a\":\n1}".to_vec()).item();
        assert_eq!((text.preview.as_str(), text.size), ("{\"a\":⏎1}", 8));
        let binary = Message::new(Direction::Received, Kind::Binary, vec![0, 1, 255]).item();
        assert!(binary.preview.ends_with("00 01 ff"), "{}", binary.preview);
        let close = Message::close(Direction::Received, 1001, "going away");
        assert_eq!(close.close_parts(), Some((1001, "going away".to_owned())));
        assert!(close.item().preview.contains("1001"));
        let long = Message::new(Direction::Sent, Kind::Text, "x".repeat(500).into_bytes());
        assert_eq!(long.item().preview.chars().count(), PREVIEW_CHARS + 1);
        assert_eq!(long.item().size, 500);
    }

    #[test]
    fn a_transcript_cuts_long_payloads_and_drops_its_oldest_messages() {
        let mut transcript = Transcript::default();
        let long = "é".repeat(MAX_PAYLOAD);
        transcript.push(Message::new(Direction::Sent, Kind::Text, long.into_bytes()));
        let kept = transcript.messages().next().expect("a message");
        assert_eq!(transcript.truncated, 1);
        assert!(
            std::str::from_utf8(&kept.data).is_ok(),
            "cut on a character"
        );
        assert!(kept.data.len() <= MAX_PAYLOAD);
        assert_eq!(kept.size, 2 * MAX_PAYLOAD);
        for _ in 0..10 {
            transcript.push(Message::new(
                Direction::Received,
                Kind::Binary,
                vec![7; MAX_PAYLOAD],
            ));
        }
        assert!(transcript.dropped > 0);
        assert!(transcript.messages().count() < 11);
    }

    #[test]
    fn the_view_keeps_the_newest_messages_and_counts_the_rest() {
        let mut view = View::new("ws://a.test".into());
        assert!(view.is_live() && !view.is_open());
        for number in 0..MAX_ITEMS + 3 {
            let message = Message::new(Direction::Sent, Kind::Text, number.to_string().into());
            view.add(message.item());
        }
        assert_eq!((view.count, view.dropped()), (MAX_ITEMS + 3, 3));
        assert_eq!(view.items.front().map(|i| i.preview.as_str()), Some("3"));
        assert_eq!(size_text(812), "812 B");
        assert_eq!(size_text(4200), "4.1 KB");
    }

    /// The scopes the grammar gives to `word`, found in `text`.
    fn scopes_of(text: &str, word: &str) -> Vec<String> {
        use syntect::{
            easy::ScopeRangeIterator,
            parsing::{ParseState, Scope, ScopeStack},
        };
        let set = crate::http::GRAMMAR.set();
        let syntax = set
            .find_syntax_by_scope(Scope::new("source.http").expect("a scope"))
            .expect("the HTTP grammar");
        let mut state = ParseState::new(syntax);
        let mut stack = ScopeStack::new();
        for line in text.split_inclusive('\n') {
            let ops = state.parse_line(line, set).expect("a parsed line");
            for (range, op) in ScopeRangeIterator::new(&ops, line) {
                stack.apply(op).expect("a scope operation");
                if line[range].trim() == word {
                    return stack.as_slice().iter().map(ToString::to_string).collect();
                }
            }
        }
        Vec::new()
    }

    #[test]
    fn the_grammar_colors_the_request_line_the_separators_and_the_messages() {
        let text = "WEBSOCKET wss://a.test/chat\nAuthorization: Bearer {{token}}\n\n{\"type\": \"hello\"}\n=== wait-for-server\n{\"n\": 1}\n===\nbye\n\n### Next\nGET http://a.test/x\n";
        let has = |word: &str, scope: &str| scopes_of(text, word).iter().any(|s| s.contains(scope));
        assert!(has("WEBSOCKET", "entity.name.tag.method.http"));
        assert!(has("Authorization", "entity.name.function.header.http"));
        assert!(has("{{token}}", "constant.numeric.template.http"));
        assert!(has("\"type\"", "entity.name.function.key.http"));
        assert!(has("=== wait-for-server", "keyword.other.directive.http"));
        assert!(has("===", "keyword.other.directive.http"));
        // The next request is read as a request again.
        assert!(has("GET", "entity.name.tag.method.http"));
        // A ws:// address is a request line too, whatever the method.
        let other = "SUBSCRIBE ws://a.test/x\n";
        assert!(
            scopes_of(other, "SUBSCRIBE")
                .iter()
                .any(|s| s.contains("method"))
        );
    }
}
