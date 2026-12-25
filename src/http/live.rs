//! Live sessions: a response that does not end by itself, followed while it arrives.
//!
//! A server-sent event stream is the first one, a WebSocket the second. The thread that follows
//! the session sends [`Up`] messages to the interface over a channel, and the interface sends
//! [`Down`] messages back: a request to stop, and for a WebSocket a message to send. Nothing here
//! knows about the editor: the interface gives [`channel`] a function that wakes it.
//!
//! [`View`] is what the interface keeps of a session: the events it received, bounded, and the
//! counters the status row shows. [`Transcript`] is what the history keeps: the lines received,
//! bounded too.

use super::{
    send::{Chunk, Opened, Response},
    sse,
    websocket::{self, Close},
};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};

/// How long the thread waits for the next piece of the body before it looks at the interface's
/// messages again, so a stop is noticed even when the server is silent.
const POLL: Duration = Duration::from_millis(100);

/// The most events the view keeps; older ones are dropped and counted.
pub const MAX_EVENTS: usize = 5_000;

/// The most bytes of lines the history keeps; older lines are dropped and counted.
pub const MAX_TRANSCRIPT: usize = 2 * 1024 * 1024;

/// What the interface can ask of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Down {
    /// End the session now and keep what was received. A WebSocket is closed with a close frame.
    Stop,
    /// Send this text as a message of a WebSocket session. A stream ignores it.
    Send(String),
}

/// An event with the time it arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub at: SystemTime,
    pub event: sse::Event,
}

/// Why a session ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The server closed the stream.
    Server,
    /// The person pressed Stop.
    Stopped,
    /// The connection broke; this says how.
    Failed(String),
}

/// What a session says when it is over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closing {
    pub reason: Reason,
    pub events: usize,
    pub bytes: u64,
    /// How long the session lasted after the headers came, in milliseconds.
    pub elapsed_ms: u128,
    /// How a WebSocket was closed, when it was.
    pub close: Option<Close>,
}

/// What the thread of a session tells the interface.
#[derive(Clone, Debug, PartialEq)]
pub enum Up {
    /// The request is on its way: what the dock says about it.
    Sent(Arc<super::sent::Sent>),
    /// The headers are in: the server answers with a stream.
    Opened(Response),
    /// What one piece of the body brought.
    Data {
        /// Everything received so far.
        bytes: u64,
        events: Vec<Received>,
        /// Things to tell the person, such as a reconnection time the server asked for.
        notes: Vec<String>,
    },
    Closed(Closing),
    /// What only a WebSocket session says.
    Socket(websocket::Event),
}

/// The interface's end of a session.
pub struct Handle {
    up: Receiver<Up>,
    down: Sender<Down>,
}

impl Handle {
    /// The messages that came since the last call.
    pub fn drain(&self) -> Vec<Up> {
        std::iter::from_fn(|| self.up.try_recv().ok()).collect()
    }

    /// Asks the session to end. A session whose thread is gone ignores it.
    pub fn send(&self, message: Down) {
        let _ = self.down.send(message);
    }
}

/// The thread's end of a session.
pub struct Link {
    up: Sender<Up>,
    down: Receiver<Down>,
    wake: Box<dyn Fn() + Send>,
}

/// A session's two ends. `wake` is called after every message, to make the interface look.
pub fn channel(wake: impl Fn() + Send + 'static) -> (Handle, Link) {
    let (up, up_receiver) = mpsc::channel();
    let (down_sender, down) = mpsc::channel();
    (
        Handle {
            up: up_receiver,
            down: down_sender,
        },
        Link {
            up,
            down,
            wake: Box::new(wake),
        },
    )
}

impl Link {
    pub(super) fn emit(&self, message: Up) {
        let _ = self.up.send(message);
        (self.wake)();
    }

    /// The next message of the interface, if one came. An interface that is gone cannot ask
    /// anything any more, which counts as a request to stop.
    pub(super) fn next_down(&self) -> Option<Down> {
        match self.down.try_recv() {
            Ok(message) => Some(message),
            Err(TryRecvError::Disconnected) => Some(Down::Stop),
            Err(TryRecvError::Empty) => None,
        }
    }

    /// Whether the interface asked to stop. Other messages are not for a stream and are dropped.
    fn stop_requested(&self) -> bool {
        while let Some(message) = self.next_down() {
            if message == Down::Stop {
                return true;
            }
        }
        false
    }
}

/// The lines of a session, as the history keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transcript {
    lines: VecDeque<String>,
    bytes: usize,
    /// How many of the oldest lines were dropped to stay within [`MAX_TRANSCRIPT`].
    pub dropped: usize,
}

impl Transcript {
    fn push(&mut self, lines: Vec<String>) {
        for line in lines {
            self.bytes += line.len() + 1;
            self.lines.push_back(line);
        }
        while self.bytes > MAX_TRANSCRIPT {
            let Some(old) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= old.len() + 1;
            self.dropped += 1;
        }
    }

    /// The lines, each ended by a line feed.
    pub fn text(&self) -> String {
        let mut text = String::with_capacity(self.bytes);
        for line in &self.lines {
            text.push_str(line);
            text.push('\n');
        }
        text
    }
}

/// What a followed session left behind.
pub struct Followed {
    /// The status and the headers, with an empty body.
    pub head: Response,
    pub transcript: Transcript,
    pub closing: Closing,
}

/// Follows an event stream until the server closes it, the connection breaks, or the interface
/// asks to stop. Blocks, so it runs in a thread of its own; reports on `link` as it goes.
pub fn follow(link: &Link, opened: Opened) -> Followed {
    let head = opened.head.clone();
    link.emit(Up::Opened(head.clone()));
    let chunks = opened.chunks();
    let started = Instant::now();
    let mut parser = sse::Parser::default();
    let mut transcript = Transcript::default();
    let (mut bytes, mut events) = (0_u64, 0_usize);
    let reason = loop {
        if link.stop_requested() {
            break Reason::Stopped;
        }
        let fed = match chunks.pieces.recv_timeout(POLL) {
            Ok(Chunk::Data(data)) => {
                bytes += data.len() as u64;
                parser.push(&data)
            }
            Ok(Chunk::End) | Err(RecvTimeoutError::Disconnected) => {
                transcript.push(parser.finish().lines);
                break Reason::Server;
            }
            Ok(Chunk::Failed(error)) => break Reason::Failed(error),
            Err(RecvTimeoutError::Timeout) => continue,
        };
        transcript.push(fed.lines);
        let (received, notes) = read(fed.items);
        events += received.len();
        link.emit(Up::Data {
            bytes,
            events: received,
            notes,
        });
    };
    chunks.stop();
    let closing = Closing {
        reason,
        events,
        bytes,
        elapsed_ms: started.elapsed().as_millis(),
        close: None,
    };
    link.emit(Up::Closed(closing.clone()));
    Followed {
        head,
        transcript,
        closing,
    }
}

/// The events of what was read, stamped, and the things worth telling the person.
fn read(items: Vec<sse::Item>) -> (Vec<Received>, Vec<String>) {
    let (mut events, mut notes) = (Vec::new(), Vec::new());
    for item in items {
        match item {
            sse::Item::Event(event) => events.push(Received {
                at: SystemTime::now(),
                event,
            }),
            sse::Item::Retry(milliseconds) => {
                notes.push(t!("http.stream.retry", ms = milliseconds).into_owned());
            }
            sse::Item::Comment(_) => {}
        }
    }
    (events, notes)
}

/// Where a session is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Open, and no event came yet.
    Waiting,
    /// Open, and receiving.
    Receiving,
    Closed(Reason),
}

/// What the interface knows of a session: kept to draw it, bounded in size.
pub struct View {
    pub response: Response,
    /// The newest [`MAX_EVENTS`] events.
    pub events: VecDeque<Received>,
    /// Every event received, also the ones dropped from `events`.
    pub count: usize,
    pub bytes: u64,
    pub state: State,
    pub opened: Instant,
    /// How long the session lasted, once it is over.
    pub elapsed: Option<Duration>,
    pub notes: Vec<String>,
}

impl View {
    pub fn new(response: Response) -> Self {
        Self {
            response,
            events: VecDeque::new(),
            count: 0,
            bytes: 0,
            state: State::Waiting,
            opened: Instant::now(),
            elapsed: None,
            notes: Vec::new(),
        }
    }

    /// Takes in what the session said. Returns whether the session is over.
    pub fn apply(&mut self, message: Up) -> bool {
        match message {
            Up::Opened(response) => self.response = response,
            Up::Data {
                bytes,
                events,
                notes,
            } => {
                self.bytes = bytes;
                self.count += events.len();
                self.events.extend(events);
                while self.events.len() > MAX_EVENTS {
                    self.events.pop_front();
                }
                self.notes.extend(notes);
                if self.count > 0 && self.state == State::Waiting {
                    self.state = State::Receiving;
                }
            }
            Up::Sent(_) | Up::Socket(_) => {}
            Up::Closed(closing) => {
                self.bytes = closing.bytes;
                self.count = closing.events;
                self.elapsed = Some(Duration::from_millis(
                    u64::try_from(closing.elapsed_ms).unwrap_or(u64::MAX),
                ));
                self.state = State::Closed(closing.reason);
                return true;
            }
        }
        false
    }

    /// How many events were dropped from `events` to stay within the limit.
    pub fn dropped(&self) -> usize {
        self.count.saturating_sub(self.events.len())
    }

    /// How long the session has lasted, or lasted in all.
    pub fn duration(&self) -> Duration {
        self.elapsed.unwrap_or_else(|| self.opened.elapsed())
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.state, State::Closed(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transcript_drops_its_oldest_lines_when_it_is_over_the_limit() {
        let mut transcript = Transcript::default();
        let line = "x".repeat(1023);
        transcript.push(vec![line.clone(); 2 * 1024 + 5]);
        assert_eq!(transcript.dropped, 5);
        assert!(transcript.text().len() <= MAX_TRANSCRIPT);
        assert!(transcript.text().starts_with(&line));
    }

    #[test]
    fn the_view_keeps_the_newest_events_and_counts_the_rest() {
        let mut view = View::new(Response {
            version: "HTTP/1.1".into(),
            status: 200,
            reason: "OK".into(),
            headers: Vec::new(),
            body: Vec::new(),
            stored: None,
            elapsed_ms: 1,
            started: SystemTime::now(),
            sent_cookie: None,
        });
        assert_eq!(view.state, State::Waiting);
        let event = |n: usize| Received {
            at: SystemTime::now(),
            event: sse::Event {
                name: "message".into(),
                data: n.to_string(),
                id: None,
            },
        };
        let events: Vec<Received> = (0..MAX_EVENTS + 3).map(event).collect();
        let over = view.apply(Up::Data {
            bytes: 10,
            events,
            notes: Vec::new(),
        });
        assert!(!over);
        assert_eq!(view.state, State::Receiving);
        assert_eq!((view.count, view.dropped()), (MAX_EVENTS + 3, 3));
        assert_eq!(
            view.events.front().map(|e| e.event.data.as_str()),
            Some("3")
        );
        let over = view.apply(Up::Closed(Closing {
            reason: Reason::Stopped,
            events: MAX_EVENTS + 3,
            bytes: 12,
            elapsed_ms: 1500,
            close: None,
        }));
        assert!(over && !view.is_open());
        assert_eq!(view.duration(), Duration::from_millis(1500));
    }

    #[test]
    fn a_dropped_handle_counts_as_a_request_to_stop() {
        let (handle, link) = channel(|| {});
        assert!(!link.stop_requested());
        handle.send(Down::Stop);
        assert!(link.stop_requested());
        let (handle, link) = channel(|| {});
        drop(handle);
        assert!(link.stop_requested());
    }

    #[test]
    fn a_message_to_send_is_not_a_request_to_stop_a_stream() {
        let (handle, link) = channel(|| {});
        handle.send(Down::Send("hello".to_owned()));
        assert!(!link.stop_requested(), "a stream has nothing to send");
        handle.send(Down::Send("again".to_owned()));
        handle.send(Down::Stop);
        assert!(link.stop_requested());
        // A WebSocket session reads every message in order.
        let (handle, link) = channel(|| {});
        handle.send(Down::Send("one".to_owned()));
        handle.send(Down::Stop);
        assert_eq!(link.next_down(), Some(Down::Send("one".to_owned())));
        assert_eq!(link.next_down(), Some(Down::Stop));
        assert_eq!(link.next_down(), None);
    }
}
