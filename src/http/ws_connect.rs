//! Opens a WebSocket connection the way an HTTP request is sent: through the proxy of the
//! settings, with the client certificate and the host checks of the environment, the headers
//! of the request and the cookies of the jar.
//!
//! The connection is a plain blocking socket with `tungstenite` on top, and `rustls` for `wss`.
//! There is no async runtime: the thread of the session waits on the socket.

use super::{
    network::{Hop, ProxyMode, Ssl},
    send::{Response, Transport, cookie_header},
    syntax::Request,
    websocket::MAX_MESSAGE,
};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme,
    StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, ring},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};
use std::{
    collections::HashSet,
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tungstenite::{
    Error as WsError, WebSocket,
    client::{IntoClientRequest, client_with_config},
    handshake::HandshakeError,
    http::{HeaderName, HeaderValue},
    protocol::WebSocketConfig,
};

/// How long a connection waits for anything when the request has no `# @timeout`.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Headers the client writes itself; a request cannot replace them.
const FIXED: [&str; 4] = [
    "upgrade",
    "connection",
    "sec-websocket-key",
    "sec-websocket-version",
];

/// The socket of a session: plain, or inside TLS.
pub(super) enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Stream {
    /// The socket underneath, which a read timeout is set on.
    pub(super) fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(socket) => socket,
            Self::Tls(stream) => &stream.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(buffer),
            Self::Tls(stream) => stream.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.write(data),
            Self::Tls(stream) => stream.write(data),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

/// An open connection, after the handshake.
pub(super) struct Connected {
    pub(super) socket: WebSocket<Stream>,
    /// The status and headers of the server's answer, with an empty body.
    pub(super) head: Response,
    /// Things worth telling the person: a header that was not sent, a proxy that was used.
    pub(super) notes: Vec<String>,
}

/// An error as a short phrase: `connection refused`, `timed out`, and not `Connection refused
/// (os error 111)`.
pub(super) fn io_text(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::ConnectionRefused => "connection refused".to_owned(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "timed out".to_owned(),
        _ => {
            let text = error.to_string();
            let text = text
                .split(" (os error")
                .next()
                .unwrap_or(&text)
                .trim()
                .to_owned();
            let mut chars = text.chars();
            chars.next().map_or(text.clone(), |first| {
                first.to_lowercase().chain(chars).collect()
            })
        }
    }
}

fn connection_error(error: &str, host: &str, port: u16) -> String {
    t!(
        "http.error.connection",
        error = format!("{error} ({host}:{port})")
    )
    .into_owned()
}

/// The TCP connection to `host:port`, the first address that answers within `timeout`.
fn tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|e| connection_error(&io_text(&e), host, port))?;
    let mut last = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(socket) => return Ok(socket),
            Err(error) => last = Some(error),
        }
    }
    let error = last.map_or_else(|| "no address".to_owned(), |error| io_text(&error));
    Err(connection_error(&error, host, port))
}

/// Asks the proxy `hop` for a tunnel to `host:port`, and reads its answer up to the blank line.
fn tunnel(socket: &mut TcpStream, hop: &Hop, host: &str, port: u16) -> Result<(), String> {
    use base64::Engine as _;
    let mut asked = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if let Some((user, password)) = &hop.auth {
        let pair = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        asked.push_str(&format!("Proxy-Authorization: Basic {pair}\r\n"));
    }
    asked.push_str("\r\n");
    let failed = |error: &io::Error| {
        t!(
            "http.ws.proxy_failed",
            host = hop.host,
            error = io_text(error)
        )
        .into_owned()
    };
    socket.write_all(asked.as_bytes()).map_err(|e| failed(&e))?;
    // One byte at a time, so that nothing of what the server sends next is taken.
    let mut answer = Vec::new();
    let mut byte = [0_u8; 1];
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() > 16 * 1024 {
            return Err(t!("http.ws.proxy_answer", host = hop.host).into_owned());
        }
        match socket.read(&mut byte) {
            Ok(0) => {
                return Err(failed(&io::Error::from(io::ErrorKind::UnexpectedEof)));
            }
            Ok(_) => answer.push(byte[0]),
            Err(error) => return Err(failed(&error)),
        }
    }
    let text = String::from_utf8_lossy(&answer);
    let status = text.lines().next().unwrap_or_default();
    if status.split_whitespace().nth(1) == Some("200") {
        Ok(())
    } else {
        Err(t!(
            "http.ws.proxy_refused",
            host = hop.host,
            status = status.trim()
        )
        .into_owned())
    }
}

/// Accepts any certificate of the host, as the environment's `verifyHostCertificate: false` asks.
#[derive(Debug)]
struct AcceptAny(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

/// The TLS settings of a connection: the roots the client trusts (or none when the host is not
/// checked) and the client certificate of the environment.
///
/// # Errors
///
/// Fails when the certificate or its key cannot be read.
fn tls_config(ssl: &Ssl) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(ring::default_provider());
    let failed = |error: String| t!("http.error.certificate", error = error).into_owned();
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| failed(e.to_string()))?;
    let builder = if ssl.verify_host {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        builder.with_root_certificates(roots)
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(
                provider.signature_verification_algorithms,
            )))
    };
    let config = match ssl.identity_pem()? {
        Some(pem) => {
            let certificates = CertificateDer::pem_slice_iter(&pem)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| failed(e.to_string()))?;
            let key = PrivateKeyDer::from_pem_slice(&pem).map_err(|e| failed(e.to_string()))?;
            builder
                .with_client_auth_cert(certificates, key)
                .map_err(|e| failed(e.to_string()))?
        }
        None => builder.with_no_client_auth(),
    };
    Ok(Arc::new(config))
}

/// The handshake request: the headers of the request on top of what the client writes, and
/// the cookie.
fn upgrade_request(
    request: &Request,
    url: &url::Url,
    cookie: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<tungstenite::handshake::client::Request, String> {
    let mut upgrade = url
        .as_str()
        .into_client_request()
        .map_err(|e| t!("http.ws.request", error = e).into_owned())?;
    let headers = upgrade.headers_mut();
    let mut named = HashSet::new();
    for (name, value) in &request.headers {
        let lower = name.to_ascii_lowercase();
        if lower == "cookie" {
            continue;
        }
        if FIXED.contains(&lower.as_str()) {
            notes.push(t!("http.ws.header_fixed", name = name).into_owned());
            continue;
        }
        let key = HeaderName::from_bytes(name.as_bytes())
            .map_err(|e| t!("http.ws.header", name = name, error = e).into_owned())?;
        let text = HeaderValue::from_str(value)
            .map_err(|e| t!("http.ws.header", name = name, error = e).into_owned())?;
        // The first header of a name replaces what the client wrote; a repeat is added.
        if named.insert(lower) {
            headers.insert(key, text);
        } else {
            headers.append(key, text);
        }
    }
    if let Some(cookie) = cookie {
        let text = HeaderValue::from_str(cookie)
            .map_err(|e| t!("http.ws.header", name = "Cookie", error = e).into_owned())?;
        headers.insert("Cookie", text);
    }
    Ok(upgrade)
}

/// What the server said when it did not switch to WebSocket.
fn handshake_failure(error: HandshakeError<tungstenite::ClientHandshake<Stream>>) -> String {
    match error {
        HandshakeError::Failure(WsError::Http(answer)) => {
            let status = answer.status();
            t!(
                "http.ws.not_upgraded",
                status = status.as_u16(),
                reason = status.canonical_reason().unwrap_or_default()
            )
            .into_owned()
        }
        HandshakeError::Failure(WsError::Io(error)) => io_text(&error),
        HandshakeError::Failure(other) => other.to_string(),
        HandshakeError::Interrupted(_) => t!("http.ws.interrupted").into_owned(),
    }
}

/// The server's answer to the handshake, as the response the history and the dock keep.
fn answer(
    reply: &tungstenite::handshake::client::Response,
    started: (SystemTime, Instant),
) -> Response {
    let headers = reply
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    Response {
        version: "HTTP/1.1".to_owned(),
        status: reply.status().as_u16(),
        reason: reply
            .status()
            .canonical_reason()
            .unwrap_or_default()
            .to_owned(),
        headers,
        body: Vec::new(),
        stored: None,
        elapsed_ms: started.1.elapsed().as_millis(),
        started: started.0,
        sent_cookie: None,
    }
}

/// The URL of a `ws` or `wss` address as the `http` or `https` one that cookies are kept by.
fn http_url(url: &url::Url) -> url::Url {
    let mut http = url.clone();
    let scheme = if url.scheme() == "wss" {
        "https"
    } else {
        "http"
    };
    // Both schemes are special, so changing from one to the other cannot fail.
    let _ = http.set_scheme(scheme);
    http
}

/// Opens the connection `request` asks for and does the handshake.
///
/// # Errors
///
/// Fails, with a sentence for the person, when the address or a header is not usable, the
/// proxy cannot be used, the certificate cannot be read, the connection cannot be made, or the
/// server does not switch to WebSocket.
pub(super) fn connect(request: &Request, transport: &Transport) -> Result<Connected, String> {
    let url = url::Url::parse(&request.url)
        .map_err(|e| t!("http.error.url", url = request.url, error = e).into_owned())?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(t!("http.ws.scheme").into_owned());
    }
    let host = url.host_str().unwrap_or_default().to_owned();
    let port = url.port_or_known_default().unwrap_or(80);
    let directives = &request.directives;
    let connect_timeout = directives.connection_timeout.unwrap_or(DEFAULT_TIMEOUT);
    let timeout = directives.timeout.unwrap_or(DEFAULT_TIMEOUT);
    let mut notes = Vec::new();
    let started = (SystemTime::now(), Instant::now());

    let hop = transport.network.proxy.tunnel(&url)?;
    let mut socket = match &hop {
        Some(hop) => tcp(&hop.host, hop.port, connect_timeout)?,
        None => tcp(&host, port, connect_timeout)?,
    };
    socket
        .set_read_timeout(Some(timeout))
        .and_then(|()| socket.set_write_timeout(Some(timeout)))
        .and_then(|()| socket.set_nodelay(true))
        .map_err(|e| connection_error(&io_text(&e), &host, port))?;
    if let Some(hop) = &hop {
        tunnel(&mut socket, hop, &host, port)?;
        notes.push(t!("http.ws.via_proxy", host = hop.host, port = hop.port).into_owned());
    } else if transport.network.proxy.mode == ProxyMode::System
        && cfg!(any(target_os = "macos", target_os = "windows"))
    {
        // Other requests may follow the network settings of the system; a tunnel cannot.
        notes.push(t!("http.ws.system_proxy").into_owned());
    }
    let stream = if url.scheme() == "wss" {
        let config = tls_config(&transport.network.ssl)?;
        let name = ServerName::try_from(host.clone())
            .map_err(|e| connection_error(&e.to_string(), &host, port))?;
        let connection = ClientConnection::new(config, name)
            .map_err(|e| connection_error(&e.to_string(), &host, port))?;
        Stream::Tls(Box::new(StreamOwned::new(connection, socket)))
    } else {
        Stream::Plain(socket)
    };

    let jar = transport.jar.as_ref().map(|(jar, _)| jar.as_ref());
    let cookie = cookie_header(&request.headers, jar, &http_url(&url));
    let upgrade = upgrade_request(request, &url, cookie.as_deref(), &mut notes)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
        .write_buffer_size(0);
    let (socket, reply) = client_with_config(upgrade, stream, Some(config))
        .map_err(|e| connection_error_text(handshake_failure(e), &host, port))?;
    let mut head = answer(&reply, started);
    head.sent_cookie = cookie;
    if let Some((jar, path)) = &transport.jar {
        if !directives.no_cookie_jar {
            let values = reply.headers().get_all("set-cookie");
            let texts: Vec<&str> = values.iter().filter_map(|v| v.to_str().ok()).collect();
            jar.store(texts, &http_url(&url));
        }
        // A jar that cannot be written is not worth failing the session for.
        let _ = jar.save(path);
    }
    Ok(Connected {
        socket,
        head,
        notes,
    })
}

/// A failure of the handshake as one sentence. A refusal of the upgrade already says what the
/// server answered, and an error of the socket says where it was going.
fn connection_error_text(text: String, host: &str, port: u16) -> String {
    if text.starts_with("the server") {
        text
    } else {
        connection_error(&text, host, port)
    }
}

#[cfg(test)]
mod tests {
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
    fn the_cookie_and_the_headers_of_the_request_go_into_the_handshake() {
        let request = Request {
            headers: vec![
                ("Authorization".into(), "Bearer t".into()),
                ("Sec-WebSocket-Protocol".into(), "chat".into()),
                ("Sec-WebSocket-Key".into(), "mine".into()),
                ("Host".into(), "other.test".into()),
            ],
            ..Request::default()
        };
        let url = url::Url::parse("ws://127.0.0.1:9/chat?room=1").unwrap();
        let mut notes = Vec::new();
        let upgrade = upgrade_request(&request, &url, Some("sid=1"), &mut notes).unwrap();
        let headers = upgrade.headers();
        assert_eq!(headers["authorization"], "Bearer t");
        assert_eq!(headers["sec-websocket-protocol"], "chat");
        assert_eq!(headers["cookie"], "sid=1");
        assert_eq!(headers["host"], "other.test");
        assert_ne!(headers["sec-websocket-key"], "mine");
        assert_eq!(
            upgrade
                .uri()
                .path_and_query()
                .map(tungstenite::http::uri::PathAndQuery::as_str),
            Some("/chat?room=1")
        );
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("Sec-WebSocket-Key"), "{notes:?}");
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
