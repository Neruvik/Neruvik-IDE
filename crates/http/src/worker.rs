//! An HTTP response owns one cancellable task. Body reads are paced by the IDE.
use crate::cookies::Jar;
use crate::transport::{self, CookieUpdate, Head, Open, ProxyMode};
use base64::Engine as _;
use neruvik_plugin_api::{BUSY, EXECUTION};
use neruvik_plugin_sdk::runtime::{self, Plugin, Request, error, result};
use reqwest::cookie::CookieStore;
use reqwest::header::HeaderValue;
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc;

const ACTIVE_LIMIT: usize = 32;
const CHUNK: usize = 256 * 1024;

/// Runs the native worker over stdio.
///
/// # Errors
/// Returns an error when the runtime or its protocol stream fails.
pub fn serve() -> io::Result<()> {
    runtime::serve(
        &transport::identity(),
        &mut Worker {
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
            requests: BTreeMap::new(),
            sockets: crate::worker_socket::Sockets::default(),
        },
    )
}

struct Worker {
    runtime: tokio::runtime::Runtime,
    requests: BTreeMap<u64, Job>,
    sockets: crate::worker_socket::Sockets,
}

struct Job {
    read: mpsc::Sender<u64>,
    task: tokio::task::JoinHandle<()>,
    pending: Arc<Mutex<Option<u64>>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
        if let Ok(mut pending) = self.pending.lock()
            && let Some(id) = pending.take()
        {
            let _ = error(id, EXECUTION, "HTTP response cancelled");
        }
    }
}

impl Plugin for Worker {
    fn initialize(&mut self, locale: &str) {
        rust_i18n::set_locale(locale);
    }

    fn request(&mut self, request: Request) -> io::Result<()> {
        self.requests.retain(|_, job| !job.task.is_finished());
        match request.method.as_str() {
            transport::OPEN => {
                let Ok(open) = request.params::<Open>() else {
                    return error(request.id, -32602, "Invalid HTTP request");
                };
                if self.requests.len() >= ACTIVE_LIMIT || self.requests.contains_key(&open.id) {
                    return error(request.id, BUSY, "HTTP worker is busy");
                }
                let session = open.id;
                let (read, inbox) = mpsc::channel(1);
                let pending = Arc::new(Mutex::new(Some(request.id)));
                let task =
                    self.runtime
                        .spawn(exchange(request.id, open, inbox, Arc::clone(&pending)));
                self.requests.insert(
                    session,
                    Job {
                        read,
                        task,
                        pending,
                    },
                );
                Ok(())
            }
            transport::READ => self.read(&request),
            transport::CLOSE => {
                let Ok(session) = request.params::<u64>() else {
                    return error(request.id, -32602, "Invalid HTTP session");
                };
                self.requests.remove(&session);
                self.sockets.remove(session);
                result(request.id, &())
            }
            _ => self.sockets.request(&request),
        }
    }

    fn shutdown(&mut self) -> io::Result<()> {
        self.requests.clear();
        self.sockets = crate::worker_socket::Sockets::default();
        Ok(())
    }
}

impl Worker {
    fn read(&self, request: &Request) -> io::Result<()> {
        let Ok(session) = request.params::<u64>() else {
            return error(request.id, -32602, "Invalid HTTP session");
        };
        let Some(job) = self.requests.get(&session) else {
            return error(request.id, EXECUTION, "HTTP response is closed");
        };
        let mut pending = job
            .pending
            .lock()
            .map_err(|_| io::Error::other("HTTP reply state poisoned"))?;
        if pending.is_some() || job.read.try_send(request.id).is_err() {
            return error(request.id, BUSY, "An HTTP read is already pending");
        }
        *pending = Some(request.id);
        Ok(())
    }
}

struct Cookies {
    jar: Jar,
    updates: Mutex<Vec<CookieUpdate>>,
    save: bool,
}

impl CookieStore for Cookies {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &url::Url) {
        if self.save {
            let headers: Vec<_> = headers
                .filter_map(|value| value.to_str().ok().map(str::to_owned))
                .collect();
            self.jar.store(headers.iter().map(String::as_str), url);
            if let Ok(mut updates) = self.updates.lock() {
                updates.push(CookieUpdate {
                    url: url.clone(),
                    headers,
                });
            }
        }
    }

    fn cookies(&self, url: &url::Url) -> Option<HeaderValue> {
        HeaderValue::from_str(&self.jar.header(url)?).ok()
    }
}

async fn exchange(
    id: u64,
    open: Open,
    mut reads: mpsc::Receiver<u64>,
    pending: Arc<Mutex<Option<u64>>>,
) {
    let clock = Instant::now();
    let timeout = open.timeout;
    let (mut response, updates) = match send(open).await {
        Ok(opened) => opened,
        Err(message) => {
            complete(&pending, id, || error(id, EXECUTION, &message));
            return;
        }
    };
    let status = response.status();
    let sse = status.is_success()
        && response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"))
            });
    let head = Head {
        version: format!("{:?}", response.version()),
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or_default().into(),
        headers: response
            .headers()
            .iter()
            .map(|(key, value)| {
                (
                    key.to_string(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect(),
        elapsed_ms: clock.elapsed().as_millis(),
        cookies: updates,
    };
    if !complete(&pending, id, || result(id, &head)) {
        return;
    }
    let mut buffer = Vec::new();
    let mut offset = 0;
    let mut ended = false;
    while let Some(id) = reads.recv().await {
        if offset == buffer.len() {
            buffer.clear();
            offset = 0;
            while !ended && buffer.len() < CHUNK {
                let deadline = (!sse).then(|| timeout.saturating_sub(clock.elapsed()));
                match read_chunk(&mut response, deadline).await {
                    Ok(Some(chunk)) => buffer.extend(chunk),
                    Ok(None) => ended = true,
                    Err(failure) => {
                        complete(&pending, id, || error(id, EXECUTION, &failure));
                        return;
                    }
                }
                if sse && !buffer.is_empty() {
                    break;
                }
            }
            if buffer.is_empty() {
                complete(&pending, id, || result(id, &String::new()));
                return;
            }
        }
        let end = (offset + CHUNK).min(buffer.len());
        let encoded = base64::engine::general_purpose::STANDARD.encode(&buffer[offset..end]);
        if !complete(&pending, id, || result(id, &encoded)) {
            return;
        }
        offset = end;
    }
}

async fn read_chunk(
    response: &mut reqwest::Response,
    timeout: Option<std::time::Duration>,
) -> Result<Option<Vec<u8>>, String> {
    let chunk = response.chunk();
    let result = if let Some(timeout) = timeout {
        tokio::time::timeout(timeout, chunk)
            .await
            .map_err(|error| error.to_string())?
    } else {
        chunk.await
    };
    result
        .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
        .map_err(|error| error.to_string())
}

fn complete(pending: &Mutex<Option<u64>>, id: u64, send: impl FnOnce() -> io::Result<()>) -> bool {
    let Ok(mut pending) = pending.lock() else {
        return false;
    };
    if pending.take() != Some(id) {
        return false;
    }
    match send() {
        Ok(()) => true,
        Err(failure) if failure.kind() == io::ErrorKind::InvalidData => {
            let _ = error(id, EXECUTION, "HTTP reply exceeds the frame limit");
            false
        }
        Err(_) => std::process::exit(1),
    }
}

async fn send(open: Open) -> Result<(reqwest::Response, Vec<CookieUpdate>), String> {
    let url = url::Url::parse(&open.url)
        .map_err(|error| t!("http.error.url", url = open.url, error = error).into_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(t!("http.error.scheme").into_owned());
    }
    let method = reqwest::Method::from_bytes(open.method.as_bytes())
        .map_err(|error| t!("http.error.method", error = error).into_owned())?;
    let redirects = if open.no_redirect {
        reqwest::redirect::Policy::none()
    } else {
        reqwest::redirect::Policy::limited(10)
    };
    let mut builder = reqwest::Client::builder()
        .connect_timeout(open.connection_timeout)
        .redirect(redirects);
    builder = match open.proxy.build()? {
        Some(proxy) => builder.proxy(proxy),
        None if open.proxy.mode == ProxyMode::Direct => builder.no_proxy(),
        None => builder,
    };
    if !open.verify_host {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if let Some(pem) = open.identity_pem {
        builder =
            builder.identity(reqwest::Identity::from_pem(&pem).map_err(|error| error.to_string())?);
    }
    let cookies = open.jar.map(|cookies| {
        Arc::new(Cookies {
            jar: Jar::from_snapshot(cookies),
            updates: Mutex::default(),
            save: open.save_cookies,
        })
    });
    if let Some(cookies) = &cookies {
        builder = builder.cookie_provider(Arc::clone(cookies));
    }
    let client = builder
        .build()
        .map_err(|error| t!("http.error.client", error = error).into_owned())?;
    let mut request = client.request(method, url.clone());
    for (name, value) in open.headers {
        request = request.header(name, value);
    }
    if let Some(body) = open.body {
        let bytes = match body {
            transport::Upload::Inline(bytes) => bytes,
            transport::Upload::File(path) => tokio::fs::read(path)
                .await
                .map_err(|error| error.to_string())?,
        };
        request = request.body(bytes);
    }
    let response = tokio::time::timeout(open.timeout, request.send())
        .await
        .map_err(|error| t!("http.error.connection", error = error).into_owned())?
        .map_err(|error| {
            let cause = cause(&error, &url);
            t!("http.error.connection", error = cause).into_owned()
        })?;
    let updates = cookies
        .and_then(|cookies| {
            cookies
                .updates
                .lock()
                .ok()
                .map(|mut updates| std::mem::take(&mut *updates))
        })
        .unwrap_or_default();
    Ok((response, updates))
}

fn cause(error: &reqwest::Error, url: &url::Url) -> String {
    let mut root: &dyn std::error::Error = error;
    while let Some(source) = root.source() {
        root = source;
    }
    let text = root.to_string();
    match (url.host_str(), url.port_or_known_default()) {
        (Some(host), Some(port)) => format!("{text} ({host}:{port})"),
        _ => text,
    }
}
