//! Attaches the IDE cookie jar and response view to the WebSocket plugin.
use super::{
    send::{Response, Transport, cookie_header},
    syntax::Request,
};
use neruvik_http::transport::{DEFAULT_TIMEOUT, WsOpen};
use std::time::SystemTime;
use tungstenite::{Error as WsError, Message};

pub(super) use neruvik_http::socket::io_text;

pub(super) enum Socket {
    Worker(super::plugin::WebSocket),
    #[cfg(test)]
    Local(Box<tungstenite::WebSocket<neruvik_http::socket::Stream>>),
}

impl Socket {
    pub(super) fn read(&mut self) -> Result<Message, WsError> {
        match self {
            Self::Worker(socket) => socket.read(),
            #[cfg(test)]
            Self::Local(socket) => socket.read(),
        }
    }

    pub(super) fn send(&mut self, text: String) -> Result<(), WsError> {
        match self {
            Self::Worker(socket) => socket.send(text),
            #[cfg(test)]
            Self::Local(socket) => socket.send(Message::text(text)),
        }
    }

    pub(super) fn close(&mut self) -> Result<(), WsError> {
        match self {
            Self::Worker(socket) => socket.close(),
            #[cfg(test)]
            Self::Local(socket) => socket.close(Some(tungstenite::protocol::CloseFrame {
                code: tungstenite::protocol::frame::coding::CloseCode::Normal,
                reason: "".into(),
            })),
        }
    }
}

pub(super) struct Connected {
    pub(super) socket: Socket,
    pub(super) head: Response,
    pub(super) notes: Vec<String>,
}

fn http_url(url: &url::Url) -> url::Url {
    let mut http = url.clone();
    let _ = http.set_scheme(if url.scheme() == "wss" {
        "https"
    } else {
        "http"
    });
    http
}

pub(super) fn connect(request: &Request, transport: &Transport) -> Result<Connected, String> {
    let url = url::Url::parse(&request.url)
        .map_err(|error| t!("http.error.url", url = request.url, error = error).into_owned())?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(t!("http.ws.scheme").into_owned());
    }
    let http = http_url(&url);
    let jar = transport.jar.as_ref().map(|(jar, _)| jar.as_ref());
    let cookie = cookie_header(&request.headers, jar, &http);
    let params = WsOpen {
        id: 0,
        url: request.url.clone(),
        headers: request.headers.clone(),
        cookie: cookie.clone(),
        timeout: request.directives.timeout.unwrap_or(DEFAULT_TIMEOUT),
        connection_timeout: request
            .directives
            .connection_timeout
            .unwrap_or(DEFAULT_TIMEOUT),
        proxy: transport.network.proxy.clone(),
        verify_host: transport.network.ssl.verify_host,
        identity_pem: if url.scheme() == "wss" {
            transport.network.ssl.identity_pem()?
        } else {
            None
        },
    };
    let started = SystemTime::now();
    let (head, socket) = open_socket(transport, params)?;
    if let Some((jar, path)) = &transport.jar {
        if !request.directives.no_cookie_jar {
            jar.store(
                head.headers
                    .iter()
                    .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
                    .map(|(_, value)| value.as_str()),
                &http,
            );
        }
        let _ = jar.save(path);
    }
    Ok(Connected {
        head: Response {
            version: "HTTP/1.1".into(),
            status: head.status,
            reason: head.reason,
            headers: head.headers,
            body: Vec::new(),
            stored: None,
            elapsed_ms: head.elapsed_ms,
            started,
            sent_cookie: cookie,
        },
        socket,
        notes: head.notes,
    })
}

fn open_socket(
    transport: &Transport,
    params: WsOpen,
) -> Result<(neruvik_http::transport::WsHead, Socket), String> {
    if let Some(client) = &transport.client {
        let (head, socket) = super::plugin::WebSocket::open(client.clone(), params)?;
        return Ok((head, Socket::Worker(socket)));
    }
    #[cfg(test)]
    {
        let connected = neruvik_http::socket::connect(&params)?;
        connected
            .socket
            .get_ref()
            .tcp()
            .set_read_timeout(Some(super::ws_session::POLL))
            .map_err(|error| io_text(&error))?;
        Ok((connected.head, Socket::Local(Box::new(connected.socket))))
    }
    #[cfg(not(test))]
    Err(t!("http.error.plugin_missing").into_owned())
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn an_io_error_reads_as_a_short_phrase() {
        let refused = io::Error::from(io::ErrorKind::ConnectionRefused);
        assert_eq!(io_text(&refused), "connection refused");
        // The text of an operating system's error differs, so the shape is what is checked.
        let other = io::Error::other("Broken pipe (os error 32)");
        assert_eq!(io_text(&other), "broken pipe");
    }

    #[test]
    fn cookies_are_kept_by_the_http_form_of_the_address() {
        let secure = url::Url::parse("wss://a.test/x").unwrap();
        assert_eq!(http_url(&secure).as_str(), "https://a.test/x");
        let plain = url::Url::parse("ws://a.test:8080/x").unwrap();
        assert_eq!(http_url(&plain).as_str(), "http://a.test:8080/x");
    }

    #[test]
    fn a_connection_that_is_refused_says_where_it_was_going() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let request = Request {
            url: format!("ws://127.0.0.1:{port}/chat"),
            ..Request::default()
        };
        let error = connect(&request, &Transport::default()).err().unwrap();
        assert!(error.contains("connection refused"), "{error}");
        assert!(error.contains(&format!("127.0.0.1:{port}")), "{error}");
        let bad = Request {
            url: "http://127.0.0.1:1/".into(),
            ..Request::default()
        };
        assert!(connect(&bad, &Transport::default()).is_err());
    }
}
