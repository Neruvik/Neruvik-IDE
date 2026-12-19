//! The native HTTP transport. Request history and cookie storage stay with the IDE.
use super::{send::Transport, syntax::Request};
use base64::Engine as _;
use neruvik_http::transport::{self, Head, Open, Upload};
use neruvik_plugin_host::{BundledPlugin, Client, Effect, Error, Host, RequestOptions};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::{self, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SESSION: AtomicU64 = AtomicU64::new(1);

pub(crate) fn host() -> Host {
    let plugin = BundledPlugin::new(transport::PLUGIN, transport::identity()).with_environment(&[
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ]);
    #[cfg(test)]
    if let Some(directory) = std::env::var_os("NERUVIK_QA_HTTP_PLUGIN_DIR") {
        return Host::installed_bundled_at(plugin, directory.into());
    }
    Host::bundled(plugin, true)
}

#[derive(Clone)]
pub(super) struct Session {
    client: Client,
    id: u64,
}

pub(super) struct Body {
    session: Session,
    bytes: io::Cursor<Vec<u8>>,
    ended: bool,
}

impl Session {
    pub(super) fn close(&self) {
        let _: Result<(), _> = self.call(
            transport::CLOSE,
            &self.id,
            Effect::ReadOnly,
            Duration::from_secs(5),
        );
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
        effect: Effect,
        timeout: Duration,
    ) -> Result<T, Error> {
        self.client.invoke(
            method,
            params,
            RequestOptions {
                locale: &rust_i18n::locale(),
                effect,
                timeout,
            },
        )
    }
}

impl io::Read for Body {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.ended {
            return Ok(0);
        }
        if self.bytes.position() == self.bytes.get_ref().len() as u64 {
            let encoded: String = self
                .session
                .call(
                    transport::READ,
                    &self.session.id,
                    Effect::ReadOnly,
                    Duration::from_hours(24),
                )
                .map_err(|error| io::Error::other(message(error)))?;
            if encoded.is_empty() {
                self.ended = true;
                return Ok(0);
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(io::Error::other)?;
            self.bytes = io::Cursor::new(bytes);
        }
        self.bytes.read(buffer)
    }
}

impl Body {
    pub(super) fn session(&self) -> Session {
        self.session.clone()
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        if !self.ended {
            self.session.close();
        }
    }
}

pub(super) fn open(
    client: Client,
    request: &Request,
    transport: &Transport,
    headers: Vec<(String, String)>,
) -> Result<(Head, Body), String> {
    let session = Session {
        client,
        id: SESSION.fetch_add(1, Ordering::Relaxed),
    };
    let body = if request.body.len() <= 64 * 1024 {
        None
    } else {
        let mut input = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
        input
            .write_all(&request.body)
            .map_err(|error| error.to_string())?;
        Some(input)
    };
    let timeout = request
        .directives
        .timeout
        .unwrap_or(transport::DEFAULT_TIMEOUT);
    let params = Open {
        id: session.id,
        method: request.method.clone(),
        url: request.url.clone(),
        headers,
        body: match body.as_ref() {
            Some(file) => Some(Upload::File(file.path().to_path_buf())),
            None if !request.body.is_empty() => Some(Upload::Inline(request.body.clone())),
            None => None,
        },
        no_redirect: request.directives.no_redirect,
        timeout,
        connection_timeout: request
            .directives
            .connection_timeout
            .unwrap_or(transport::DEFAULT_TIMEOUT),
        proxy: transport.network.proxy.clone(),
        verify_host: transport.network.ssl.verify_host,
        identity_pem: transport.network.ssl.identity_pem()?,
        jar: transport.jar.as_ref().map(|(jar, _)| jar.snapshot()),
        save_cookies: !request.directives.no_cookie_jar,
    };
    let effect = if matches!(request.method.as_str(), "GET" | "HEAD") {
        Effect::ReadOnly
    } else {
        Effect::MayWrite
    };
    let head: Result<Head, _> = session.call(
        transport::OPEN,
        &params,
        effect,
        timeout.saturating_add(Duration::from_secs(10)),
    );
    let head = match head {
        Ok(head) => head,
        Err(error) => {
            session.close();
            return Err(message(error));
        }
    };
    if let Some((jar, _)) = &transport.jar {
        for update in &head.cookies {
            jar.store(update.headers.iter().map(String::as_str), &update.url);
        }
    }
    Ok((
        head,
        Body {
            session,
            bytes: io::Cursor::new(Vec::new()),
            ended: false,
        },
    ))
}

fn message(error: Error) -> String {
    match error {
        Error::Backend(message) => message,
        Error::Disabled => t!("http.error.plugin_disabled").into_owned(),
        Error::Missing | Error::Incompatible | Error::Installation => {
            t!("http.error.plugin_missing").into_owned()
        }
        Error::OutcomeUnknown => t!("http.error.plugin_unknown").into_owned(),
        _ => t!("http.error.plugin_io").into_owned(),
    }
}

pub(super) struct WebSocket(Session);

impl WebSocket {
    pub(super) fn open(
        client: Client,
        mut params: transport::WsOpen,
    ) -> Result<(transport::WsHead, Self), String> {
        let id = SESSION.fetch_add(1, Ordering::Relaxed);
        params.id = id;
        let session = Session { client, id };
        let timeout = params
            .connection_timeout
            .saturating_add(params.timeout)
            .saturating_add(Duration::from_secs(5));
        match session.call(transport::WS_OPEN, &params, Effect::ReadOnly, timeout) {
            Ok(head) => Ok((head, Self(session))),
            Err(error) => {
                session.close();
                Err(message(error))
            }
        }
    }

    pub(super) fn send(&self, text: String) -> Result<(), tungstenite::Error> {
        self.call(
            transport::WS_SEND,
            &transport::WsSend {
                id: self.0.id,
                text,
            },
        )
    }

    pub(super) fn close(&self) -> Result<(), tungstenite::Error> {
        self.call(transport::WS_CLOSE, &self.0.id)
    }

    pub(super) fn read(&self) -> Result<tungstenite::Message, tungstenite::Error> {
        use transport::WsRead;
        use tungstenite::{
            Error, Message,
            protocol::{CloseFrame, frame::coding::CloseCode},
        };
        match self.call(transport::WS_READ, &self.0.id)? {
            WsRead::Frame { opcode, data } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(ws_io)?;
                match opcode {
                    1 => Ok(Message::text(String::from_utf8(bytes).map_err(ws_io)?)),
                    2 => Ok(Message::binary(bytes)),
                    9 => Ok(Message::Ping(bytes.into())),
                    10 => Ok(Message::Pong(bytes.into())),
                    _ => Err(ws_io("Invalid WebSocket opcode")),
                }
            }
            WsRead::Close { code, reason } => Ok(Message::Close(code.map(|code| CloseFrame {
                code: CloseCode::from(code),
                reason: reason.into(),
            }))),
            WsRead::Idle => Err(Error::Io(io::Error::from(io::ErrorKind::WouldBlock))),
            WsRead::End => Err(Error::ConnectionClosed),
            WsRead::Failed { message } => Err(ws_io(message)),
        }
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<T, tungstenite::Error> {
        self.0
            .call(
                method,
                params,
                if method == transport::WS_SEND {
                    Effect::MayWrite
                } else {
                    Effect::ReadOnly
                },
                Duration::from_secs(65),
            )
            .map_err(|error| ws_io(message(error)))
    }
}

impl Drop for WebSocket {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn ws_io(error: impl std::fmt::Display) -> tungstenite::Error {
    tungstenite::Error::Io(io::Error::other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader, Read as _};
    use std::net::TcpListener;

    #[test]
    fn closing_a_silent_stream_leaves_another_response_running() -> io::Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        let fixture = std::thread::spawn(move || -> io::Result<bool> {
            let (mut stream, _) = listener.accept()?;
            read_headers(&stream)?;
            stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )?;
            let (mut regular, _) = listener.accept()?;
            read_headers(&regular)?;
            regular.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone",
            )?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            Ok(stream.read(&mut [0])? == 0)
        });
        let host = host();
        let request = |path| Request {
            method: "GET".into(),
            url: format!("http://{address}/{path}"),
            ..Request::default()
        };
        let (head, mut stream) = open(
            host.client(),
            &request("events"),
            &Transport::default(),
            vec![],
        )
        .unwrap();
        assert_eq!(head.status, 200);
        let session = stream.session();
        let pending_read = std::thread::spawn(move || stream.read(&mut [0]));
        let (_, mut regular) = open(
            host.client(),
            &request("regular"),
            &Transport::default(),
            vec![],
        )
        .unwrap();
        session.close();
        assert!(pending_read.join().unwrap().is_err());
        let mut text = String::new();
        regular.read_to_string(&mut text)?;
        assert_eq!(text, "done");
        assert!(fixture.join().unwrap()?);
        Ok(())
    }

    fn read_headers(stream: &std::net::TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut headers = BufReader::new(stream);
        loop {
            let mut line = String::new();
            if headers.read_line(&mut line)? == 0 || line == "\r\n" {
                return Ok(());
            }
        }
    }
}
