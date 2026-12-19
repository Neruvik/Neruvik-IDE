use crate::socket::{self, io_text};
use crate::transport::{self, WsOpen, WsRead, WsSend};
use base64::Engine as _;
use neruvik_plugin_api::{BUSY, EXECUTION};
use neruvik_plugin_sdk::runtime::{Request, error, result};
use std::collections::BTreeMap;
use std::io;
use std::sync::mpsc;
use std::time::Duration;
use tungstenite::{
    Error, Message,
    protocol::{CloseFrame, frame::coding::CloseCode},
};

#[derive(Default)]
pub(super) struct Sockets {
    jobs: BTreeMap<u64, mpsc::SyncSender<Call>>,
}

enum Call {
    Read(u64),
    Send(u64, String),
    Close(u64),
}

impl Sockets {
    pub(super) fn remove(&mut self, id: u64) {
        self.jobs.remove(&id);
    }

    pub(super) fn request(&mut self, request: &Request) -> io::Result<()> {
        let id = request.id;
        match request.method.as_str() {
            transport::WS_OPEN => {
                let Ok(open) = request.params::<WsOpen>() else {
                    return error(id, -32602, "Invalid WebSocket request");
                };
                if self.jobs.len() >= 32 || self.jobs.contains_key(&open.id) {
                    return error(id, BUSY, "WebSocket worker is busy");
                }
                let session = open.id;
                let (queue, inbox) = mpsc::sync_channel(2);
                std::thread::Builder::new()
                    .name("websocket-session".into())
                    .spawn(move || run(id, &open, &inbox))?;
                self.jobs.insert(session, queue);
                Ok(())
            }
            transport::WS_SEND => {
                let Ok(send) = request.params::<WsSend>() else {
                    return error(id, -32602, "Invalid WebSocket message");
                };
                self.dispatch(send.id, id, Call::Send(id, send.text))
            }
            transport::WS_READ | transport::WS_CLOSE => {
                let Ok(session) = request.params::<u64>() else {
                    return error(id, -32602, "Invalid WebSocket session");
                };
                let call = if request.method == transport::WS_READ {
                    Call::Read(id)
                } else {
                    Call::Close(id)
                };
                self.dispatch(session, id, call)
            }
            _ => error(id, -32601, "Unknown WebSocket method"),
        }
    }

    fn dispatch(&mut self, session: u64, id: u64, call: Call) -> io::Result<()> {
        let Some(queue) = self.jobs.get(&session) else {
            return error(id, EXECUTION, "WebSocket session is closed");
        };
        match queue.try_send(call) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => error(id, BUSY, "WebSocket session is busy"),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.jobs.remove(&session);
                result(id, &WsRead::End)
            }
        }
    }
}

fn run(id: u64, open: &WsOpen, inbox: &mpsc::Receiver<Call>) {
    let connected = socket::connect(open).and_then(|connected| {
        connected
            .socket
            .get_ref()
            .tcp()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|error| io_text(&error))?;
        Ok(connected)
    });
    let mut connected = match connected {
        Ok(connected) => connected,
        Err(message) => {
            let _ = error(id, EXECUTION, &message);
            return;
        }
    };
    if !reply(id, &connected.head) {
        return;
    }
    while let Ok(call) = inbox.recv() {
        let sent = match call {
            Call::Read(id) => reply(id, &read(connected.socket.read())),
            Call::Send(id, text) => write(id, connected.socket.send(Message::text(text))),
            Call::Close(id) => write(
                id,
                connected.socket.close(Some(CloseFrame {
                    code: CloseCode::Normal,
                    reason: "".into(),
                })),
            ),
        };
        if !sent {
            return;
        }
    }
}

fn read(frame: Result<Message, Error>) -> WsRead {
    let payload = |opcode, bytes: &[u8]| WsRead::Frame {
        opcode,
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    match frame {
        Ok(Message::Text(text)) => payload(1, text.as_str().as_bytes()),
        Ok(Message::Binary(data)) => payload(2, &data),
        Ok(Message::Ping(data)) => payload(9, &data),
        Ok(Message::Pong(data)) => payload(10, &data),
        Ok(Message::Close(frame)) => frame.map_or(
            WsRead::Close {
                code: None,
                reason: String::new(),
            },
            |frame| WsRead::Close {
                code: Some(u16::from(frame.code)),
                reason: frame.reason.to_string(),
            },
        ),
        Ok(Message::Frame(_)) => WsRead::Idle,
        Err(Error::ConnectionClosed | Error::AlreadyClosed) => WsRead::End,
        Err(Error::Io(error))
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            WsRead::Idle
        }
        Err(Error::Io(error)) => WsRead::Failed {
            message: io_text(&error),
        },
        Err(error) => WsRead::Failed {
            message: error.to_string(),
        },
    }
}

fn write(id: u64, sent: Result<(), Error>) -> bool {
    match sent {
        Ok(()) => reply(id, &()),
        Err(failure) => error(id, EXECUTION, &failure.to_string()).is_ok(),
    }
}

fn reply(id: u64, result_value: &impl serde::Serialize) -> bool {
    match result(id, result_value) {
        Ok(()) => true,
        Err(failure) if failure.kind() == io::ErrorKind::InvalidData => {
            let _ = error(id, EXECUTION, "WebSocket reply exceeds the frame limit");
            false
        }
        Err(_) => std::process::exit(1),
    }
}
