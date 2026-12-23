//! The five ways to get an OAuth 2.0 token, and the refreshing of one.
//!
//! Everything blocks, so this runs in a thread that is not the interface's. Interactive flows
//! hand a URL to [`Flow::browser`] and wait for the redirect on a local port.

use super::{
    config::{Challenge, ClientAuth, Config, Grant},
    log::Log,
    store::Store,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use std::{
    collections::BTreeMap,
    io::{Read as _, Write as _},
    net::TcpListener,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// How long before it runs out a token counts as expired.
const MARGIN: u64 = 30;
const TOKEN_LIMIT: u64 = 1024 * 1024;

/// A token as it is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_field_names,
    reason = "the fields carry the names of the OAuth answer they come from"
)]
pub struct Token {
    pub access_token: String,
    pub token_type: String,
    pub refresh_token: Option<String>,
    /// When it stops working, in seconds since 1970; `None` when it does not say.
    pub expires_at: Option<u64>,
    pub scope: Option<String>,
}

impl Token {
    /// Whether it still works at `now`.
    pub fn fresh(&self, now: u64) -> bool {
        self.expires_at.is_none_or(|at| at > now + MARGIN)
    }
}

/// What a flow may use: the log, a way to open a browser, and how long to wait for a person.
pub struct Flow<'a> {
    pub transport: Option<&'a neruvik_plugin_host::Client>,
    pub log: &'a Log,
    pub browser: &'a (dyn Fn(&str) + Send + Sync),
    /// The longest a person is waited for.
    pub wait: Duration,
    /// Seconds since 1970 now.
    pub now: &'a (dyn Fn() -> u64 + Send + Sync),
    /// Overrides the polling interval the server asks for. For tests.
    pub poll: Option<Duration>,
}

/// The seconds since 1970.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What to do about the token that is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Force {
    /// Use it while it works, refresh it when it does not, ask only when that fails.
    No,
    /// Refresh it now, and ask when that is not possible.
    Refresh,
    /// Ask again whatever is kept.
    Acquire,
}

fn random(bytes: usize) -> Vec<u8> {
    let mut buffer = vec![0_u8; bytes];
    // A system without randomness cannot make a safe flow; zeros would make a guessable one.
    getrandom::fill(&mut buffer).unwrap_or_else(|_| buffer.iter_mut().for_each(|b| *b = 0xA5));
    buffer
}

fn url_safe(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The token of the entry `key`, from the store or from a flow. Whatever comes of a flow is
/// kept.
///
/// # Errors
///
/// Fails with what the server or the person's browser said.
pub fn token(
    config: &Config,
    key: &str,
    store: &dyn Store,
    flow: &Flow<'_>,
    force: Force,
) -> Result<Token, String> {
    flow.log.hide(&config.client_secret);
    flow.log.hide(&config.password);
    let kept = store.load(key);
    let now = (flow.now)();
    if force == Force::No
        && let Some(token) = kept.as_ref().filter(|token| token.fresh(now))
    {
        flow.log.add(true, t!("http.auth.log.stored"), "");
        return Ok(token.clone());
    }
    let mut obtained = None;
    if force != Force::Acquire
        && let Some(refresh) = kept.as_ref().and_then(|token| token.refresh_token.clone())
    {
        match refreshed(config, &refresh, flow) {
            Ok(token) => obtained = Some(token),
            Err(error) => flow
                .log
                .add(false, t!("http.auth.log.refresh_failed"), &error),
        }
    }
    let token = match obtained {
        Some(token) => token,
        None => acquire(config, flow)?,
    };
    // A refresh answer often leaves out the refresh token that is still good.
    let token = Token {
        refresh_token: token
            .refresh_token
            .clone()
            .or_else(|| kept.and_then(|old| old.refresh_token)),
        ..token
    };
    match store.save(key, &token) {
        Ok(super::store::Kept::Keyring) => {
            flow.log.add(true, t!("http.auth.log.saved_keyring"), "");
        }
        Ok(super::store::Kept::Session) => {
            flow.log.add(true, t!("http.auth.log.saved_session"), "");
        }
        Err(error) => flow.log.add(false, t!("http.auth.log.save_failed"), &error),
    }
    Ok(token)
}

fn acquire(config: &Config, flow: &Flow<'_>) -> Result<Token, String> {
    let scope = ("scope", config.scope.clone());
    match config.grant {
        Grant::ClientCredentials => post_token(
            config,
            vec![("grant_type", "client_credentials".into()), scope],
            flow,
            &t!("http.auth.log.credentials"),
        ),
        Grant::Password => {
            flow.log.hide(&config.password);
            post_token(
                config,
                vec![
                    ("grant_type", "password".into()),
                    ("username", config.username.clone()),
                    ("password", config.password.clone()),
                    scope,
                ],
                flow,
                &t!("http.auth.log.password"),
            )
        }
        Grant::AuthorizationCode => authorization_code(config, flow),
        Grant::Implicit => implicit(config, flow),
        Grant::DeviceAuthorization => device(config, flow),
    }
}

fn refreshed(config: &Config, refresh: &str, flow: &Flow<'_>) -> Result<Token, String> {
    flow.log.hide(refresh);
    post_token(
        config,
        vec![
            ("grant_type", "refresh_token".into()),
            ("refresh_token", refresh.to_owned()),
            ("scope", config.scope.clone()),
        ],
        flow,
        &t!("http.auth.log.refreshed"),
    )
}

fn post_form(
    flow: &Flow<'_>,
    url: &str,
    values: &[(String, String)],
    basic: Option<(&str, &str)>,
) -> Result<(reqwest::StatusCode, String), String> {
    let Some(client) = flow.transport else {
        #[cfg(test)]
        {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(|error| error.to_string())?;
            let mut request = client.post(url).header("Accept", "application/json");
            if let Some((user, password)) = basic {
                request = request.basic_auth(user, Some(password));
            }
            let response = request
                .form(values)
                .send()
                .map_err(|error| error.to_string())?;
            return Ok((
                response.status(),
                response.text().map_err(|error| error.to_string())?,
            ));
        }
        #[cfg(not(test))]
        return Err(t!("http.error.plugin_missing").into_owned());
    };
    let form = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(values)
        .finish();
    let mut headers = vec![
        ("Accept".into(), "application/json".into()),
        (
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ),
    ];
    if let Some((user, password)) = basic {
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        headers.push(("Authorization".into(), format!("Basic {encoded}")));
    }
    let request = crate::http::syntax::Request {
        method: "POST".into(),
        url: url.into(),
        body: form.into_bytes(),
        directives: crate::http::syntax::Directives {
            timeout: Some(Duration::from_secs(30)),
            ..Default::default()
        },
        ..Default::default()
    };
    let (head, body) = crate::http::plugin::open(
        client.clone(),
        &request,
        &crate::http::send::Transport::default(),
        headers,
    )?;
    let status = reqwest::StatusCode::from_u16(head.status).map_err(|error| error.to_string())?;
    let mut text = Vec::new();
    body.take(TOKEN_LIMIT + 1)
        .read_to_end(&mut text)
        .map_err(|error| error.to_string())?;
    if text.len() as u64 > TOKEN_LIMIT {
        return Err(t!("http.error.plugin_io").into_owned());
    }
    Ok((status, String::from_utf8_lossy(&text).into_owned()))
}

/// `POST /path · 200 OK`.
fn exchange_note(method: &str, url: &str, status: reqwest::StatusCode) -> String {
    let path =
        url::Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned());
    let reason = status.canonical_reason().unwrap_or_default();
    format!("{method} {path}  ·  {} {reason}", status.as_u16())
        .trim_end()
        .to_owned()
}

/// Sends a request to the token endpoint, with the client's credentials as the entry says,
/// and reads the token from the answer.
fn post_token(
    config: &Config,
    params: Vec<(&str, String)>,
    flow: &Flow<'_>,
    title: &str,
) -> Result<Token, String> {
    let mut form: Vec<(String, String)> = params
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    form.extend(config.token_params.iter().cloned());
    let mut basic = None;
    let mut note = String::new();
    if !config.client_id.is_empty() {
        if config.client_auth == ClientAuth::Basic && !config.client_secret.is_empty() {
            basic = Some((config.client_id.as_str(), config.client_secret.as_str()));
            note = "  ·  Authorization: Basic ***".to_owned();
        } else {
            form.push(("client_id".into(), config.client_id.clone()));
            if !config.client_secret.is_empty() {
                form.push(("client_secret".into(), config.client_secret.clone()));
                note = "  ·  client_secret=***".to_owned();
            }
        }
    }
    let (status, text) = post_form(flow, &config.token_url, &form, basic).map_err(|error| {
        let message = t!(
            "http.auth.error.request",
            url = config.token_url,
            error = error
        )
        .into_owned();
        flow.log.add(false, title, &message);
        message
    })?;
    let detail = format!("{}{note}", exchange_note("POST", &config.token_url, status));
    let parsed = parse_token(&text, status.is_success(), (flow.now)());
    flow.log.add(parsed.is_ok(), title, &detail);
    if let Err(error) = &parsed {
        flow.log.add(false, t!("http.auth.log.refused"), error);
    }
    parsed
}

/// The token in a token endpoint's answer.
fn parse_token(text: &str, success: bool, now: u64) -> Result<Token, String> {
    let json: serde_json::Value = serde_json::from_str(text).map_err(|_| {
        t!(
            "http.auth.error.not_json",
            answer = text.chars().take(120).collect::<String>()
        )
        .into_owned()
    })?;
    let field = |name: &str| {
        json.get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    if let Some(error) = field("error") {
        return Err(match field("error_description") {
            Some(description) => format!("{error}: {description}"),
            None => error,
        });
    }
    let access = field("access_token").ok_or_else(|| {
        if success {
            t!("http.auth.error.no_token").into_owned()
        } else {
            text.chars().take(120).collect()
        }
    })?;
    let expires_in = json.get("expires_in").and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
    });
    Ok(Token {
        access_token: access,
        token_type: field("token_type").unwrap_or_else(|| "Bearer".to_owned()),
        refresh_token: field("refresh_token"),
        expires_at: expires_in.map(|seconds| now + seconds),
        scope: field("scope"),
    })
}

/// The authorization request: its URL, and the state that must come back with the answer.
fn authorization_url(
    config: &Config,
    kind: &str,
    state: &str,
    challenge: Option<(&str, &str)>,
) -> Result<String, String> {
    let mut url = url::Url::parse(&config.auth_url).map_err(|error| {
        t!("http.auth.error.url", url = config.auth_url, error = error).into_owned()
    })?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("response_type", kind);
        query.append_pair("client_id", &config.client_id);
        query.append_pair("redirect_uri", &config.redirect_url);
        if !config.scope.is_empty() {
            query.append_pair("scope", &config.scope);
        }
        query.append_pair("state", state);
        if let Some((challenge, method)) = challenge {
            query.append_pair("code_challenge", challenge);
            query.append_pair("code_challenge_method", method);
        }
        for (name, value) in &config.auth_params {
            query.append_pair(name, value);
        }
    }
    Ok(url.into())
}

fn authorization_code(config: &Config, flow: &Flow<'_>) -> Result<Token, String> {
    let state = hex(&random(16));
    let verifier = config.pkce.map(|_| url_safe(&random(48)));
    flow.log.hide(verifier.as_deref().unwrap_or_default());
    let challenge = match (config.pkce, &verifier) {
        (Some(Challenge::Sha256), Some(verifier)) => {
            Some((url_safe(&sha2::Sha256::digest(verifier.as_bytes())), "S256"))
        }
        (Some(Challenge::Plain), Some(verifier)) => Some((verifier.clone(), "plain")),
        _ => None,
    };
    let url = authorization_url(
        config,
        "code",
        &state,
        challenge
            .as_ref()
            .map(|(value, method)| (value.as_str(), *method)),
    )?;
    let params = redirect(config, flow, &url, &state, false)?;
    let code = params
        .get("code")
        .ok_or_else(|| t!("http.auth.error.no_code").into_owned())?;
    flow.log.hide(code);
    post_token(
        config,
        vec![
            ("grant_type", "authorization_code".into()),
            ("code", code.clone()),
            ("redirect_uri", config.redirect_url.clone()),
            ("code_verifier", verifier.unwrap_or_default()),
        ],
        flow,
        &t!("http.auth.log.exchanged_code"),
    )
}

fn implicit(config: &Config, flow: &Flow<'_>) -> Result<Token, String> {
    let state = hex(&random(16));
    let url = authorization_url(config, "token", &state, None)?;
    let params = redirect(config, flow, &url, &state, true)?;
    let access = params
        .get("access_token")
        .ok_or_else(|| t!("http.auth.error.no_token").into_owned())?;
    flow.log.hide(access);
    let now = (flow.now)();
    Ok(Token {
        access_token: access.clone(),
        token_type: params
            .get("token_type")
            .cloned()
            .unwrap_or_else(|| "Bearer".into()),
        refresh_token: None,
        expires_at: params
            .get("expires_in")
            .and_then(|seconds| seconds.parse::<u64>().ok())
            .map(|seconds| now + seconds),
        scope: params.get("scope").cloned(),
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Opens `url` in the browser and waits for the redirect to the entry's redirect URL on a
/// local port. Returns the parameters of the redirect.
fn redirect(
    config: &Config,
    flow: &Flow<'_>,
    url: &str,
    state: &str,
    fragment: bool,
) -> Result<BTreeMap<String, String>, String> {
    let target = url::Url::parse(&config.redirect_url).map_err(|error| {
        t!(
            "http.auth.error.url",
            url = config.redirect_url,
            error = error
        )
        .into_owned()
    })?;
    let local = matches!(target.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    let port = target
        .port_or_known_default()
        .filter(|_| local)
        .ok_or_else(|| t!("http.auth.error.redirect", url = config.redirect_url).into_owned())?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|error| t!("http.auth.error.port", port = port, error = error).into_owned())?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    flow.log.add(
        true,
        t!("http.auth.log.opened"),
        url.strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(url),
    );
    (flow.browser)(url);
    let deadline = Instant::now() + flow.wait;
    let (sender, receiver) = std::sync::mpsc::channel();
    // Each connection has its own thread: a browser that connects and says nothing must not
    // keep the real redirect waiting.
    std::thread::scope(|scope| {
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let sender = sender.clone();
                    let path = target.path();
                    scope.spawn(move || {
                        let _ = sender.send(serve(stream, path, state, fragment, flow));
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    match receiver.try_recv() {
                        Ok(Ok(Some(params))) => return Ok(params),
                        Ok(Err(message)) => return Err(message),
                        Ok(Ok(None)) | Err(_) => {}
                    }
                    if Instant::now() > deadline {
                        let message =
                            t!("http.auth.error.timeout", secs = flow.wait.as_secs()).into_owned();
                        flow.log.add(false, t!("http.auth.log.redirect"), &message);
                        return Err(message);
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    })
}

fn respond(mut stream: std::net::TcpStream, status: &str, body: &str) {
    let text = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    // A browser that went away is not an error of the flow.
    let _ = stream.write_all(text.as_bytes());
}

/// Answers one request to the redirect port. `Ok(None)` means it was not the redirect.
fn serve(
    mut stream: std::net::TcpStream,
    path: &str,
    state: &str,
    fragment: bool,
    flow: &Flow<'_>,
) -> Result<Option<BTreeMap<String, String>>, String> {
    stream
        .set_nonblocking(false)
        .map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| error.to_string())?;
    let mut head = Vec::new();
    let mut buffer = [0_u8; 2048];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") && head.len() < 16 * 1024 {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => head.extend_from_slice(&buffer[..count]),
        }
    }
    let text = String::from_utf8_lossy(&head);
    let target = text
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let (request_path, query) = target.split_once('?').unwrap_or((&target, ""));
    if request_path != path {
        respond(stream, "404 Not Found", "<p>Not found</p>");
        return Ok(None);
    }
    let params: BTreeMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    if fragment && !params.contains_key("access_token") && !params.contains_key("error") {
        // The browser keeps the fragment to itself; this page hands it over as a query.
        respond(
            stream,
            "200 OK",
            "<script>var h=location.hash.slice(1);if(h){location.replace(location.pathname+'?'+h)}else{document.body.textContent='No token in the redirect'}</script>",
        );
        return Ok(None);
    }
    flow.log.add(
        true,
        t!("http.auth.log.redirect"),
        &format!("http://localhost{request_path}?{query}"),
    );
    if let Some(error) = params.get("error") {
        respond(
            stream,
            "400 Bad Request",
            "<p>Sign-in failed. You can close this tab.</p>",
        );
        return Err(match params.get("error_description") {
            Some(description) => format!("{error}: {description}"),
            None => error.clone(),
        });
    }
    if params.get("state").map(String::as_str) != Some(state) {
        respond(
            stream,
            "400 Bad Request",
            "<p>Sign-in failed: wrong state. You can close this tab.</p>",
        );
        let message = t!("http.auth.error.state").into_owned();
        flow.log.add(false, t!("http.auth.log.redirect"), &message);
        return Err(message);
    }
    respond(
        stream,
        "200 OK",
        "<!doctype html><meta charset=utf-8><title>Neruvik</title><body style=\"font-family:sans-serif;text-align:center;margin-top:20vh\"><h2>Signed in</h2><p>You can close this tab and go back to Neruvik.</p>",
    );
    Ok(Some(params))
}

fn device(config: &Config, flow: &Flow<'_>) -> Result<Token, String> {
    let mut form = vec![("client_id".to_owned(), config.client_id.clone())];
    if !config.scope.is_empty() {
        form.push(("scope".into(), config.scope.clone()));
    }
    form.extend(config.auth_params.iter().cloned());
    let (status, text) = post_form(flow, &config.device_url, &form, None).map_err(|error| {
        t!(
            "http.auth.error.request",
            url = config.device_url,
            error = error
        )
        .into_owned()
    })?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|_| {
        t!(
            "http.auth.error.not_json",
            answer = text.chars().take(120).collect::<String>()
        )
        .into_owned()
    })?;
    let field = |name: &str| {
        json.get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    flow.log.add(
        status.is_success(),
        t!("http.auth.log.device"),
        &exchange_note("POST", &config.device_url, status),
    );
    let (Some(device_code), Some(user_code), Some(uri)) = (
        field("device_code"),
        field("user_code"),
        field("verification_uri").or_else(|| field("verification_url")),
    ) else {
        return Err(field("error_description")
            .or_else(|| field("error"))
            .unwrap_or_else(|| t!("http.auth.error.device").into_owned()));
    };
    flow.log.hide(&device_code);
    flow.log.add(
        true,
        t!("http.auth.log.device_code", code = user_code),
        &uri,
    );
    (flow.browser)(&field("verification_uri_complete").unwrap_or(uri));
    let mut interval = flow.poll.unwrap_or_else(|| {
        Duration::from_secs(
            json.get("interval")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(5)
                .max(1),
        )
    });
    let lifetime = json
        .get("expires_in")
        .and_then(serde_json::Value::as_u64)
        .map_or(flow.wait, Duration::from_secs)
        .min(flow.wait);
    let deadline = Instant::now() + lifetime;
    loop {
        if Instant::now() > deadline {
            let message = t!("http.auth.error.timeout", secs = lifetime.as_secs()).into_owned();
            flow.log.add(false, t!("http.auth.log.polled"), &message);
            return Err(message);
        }
        std::thread::sleep(interval);
        let silent = Flow {
            transport: flow.transport,
            log: &Log::default(),
            browser: flow.browser,
            wait: flow.wait,
            now: flow.now,
            poll: flow.poll,
        };
        let polled = post_token(
            config,
            vec![
                (
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:device_code".into(),
                ),
                ("device_code", device_code.clone()),
            ],
            &silent,
            "",
        );
        match polled {
            Ok(token) => {
                flow.log.add(true, t!("http.auth.log.polled"), "");
                return Ok(token);
            }
            Err(error) if error.starts_with("authorization_pending") => {}
            Err(error) if error.starts_with("slow_down") => interval += Duration::from_secs(5),
            Err(error) => {
                flow.log.add(false, t!("http.auth.log.polled"), &error);
                return Err(error);
            }
        }
    }
}
