// Use the shared catalog with rust-i18n's default (unminified) keys.
use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
use rust_i18n::t;

use neruvik_plugin_api::elastic::{
    Auth, Config, HttpResponse, check_transport, endpoint, request_body,
};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;

const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

/// # Errors
/// Fails when the trusted certificates cannot be loaded or the client cannot be built.
fn client(config: &Config, url: &url::Url) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none());
    if let Some(path) = config.ca_path(url)? {
        let pem = std::fs::read(path).map_err(|error| {
            t!("es.connection.ca_read", path = path, error = error).into_owned()
        })?;
        let certificates = reqwest::Certificate::from_pem_bundle(&pem).map_err(|error| {
            t!("es.connection.ca_invalid", path = path, error = error).into_owned()
        })?;
        if certificates.is_empty() {
            return Err(t!("es.connection.ca_empty", path = path).into_owned());
        }
        for certificate in certificates {
            builder = builder.add_root_certificate(certificate);
        }
    }
    builder
        .build()
        .map_err(|error| t!("elasticsearch.error.client", error = error).into_owned())
}

#[derive(Debug)]
pub struct ExecutionError {
    pub message: String,
    pub dispatched: bool,
}

impl From<String> for ExecutionError {
    fn from(message: String) -> Self {
        Self {
            message,
            dispatched: false,
        }
    }
}

impl std::fmt::Display for ExecutionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ExecutionError {}

/// # Errors
/// Returns the validation, transport or response error for this single request.
pub fn execute(
    config: &Config,
    secret: Option<&str>,
    method: reqwest::Method,
    path: &str,
    body: &str,
) -> Result<HttpResponse, ExecutionError> {
    let url = endpoint(&config.url, path)?;
    if config.auth != Auth::None {
        check_transport(&url)?;
    }
    let client = client(config, &url)?;
    let payload = request_body(url.path(), body);
    let mut request = client
        .request(method, url)
        .header(reqwest::header::ACCEPT, "application/json");
    match config.auth {
        Auth::None => {}
        Auth::Basic => request = request.basic_auth(&config.username, secret),
        Auth::ApiKey => {
            request = request.header(
                reqwest::header::AUTHORIZATION,
                format!("ApiKey {}", secret.unwrap_or_default()),
            );
        }
    }
    if let Some((content_type, body)) = payload {
        request = request
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body.into_owned());
    }
    let response = request.send().map_err(|error| ExecutionError {
        message: t!(
            "elasticsearch.error.connection",
            error = error.without_url()
        )
        .into_owned(),
        dispatched: true,
    })?;
    let code = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter(|(name, _)| !name.as_str().eq_ignore_ascii_case("set-cookie"))
        .map(|(name, value)| {
            let value = if value.is_sensitive() {
                "<redacted>"
            } else {
                value.to_str().unwrap_or("<binary>")
            };
            (name.to_string(), value.to_owned())
        })
        .collect();
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ExecutionError {
            message: t!("elasticsearch.error.read", error = error).into_owned(),
            dispatched: true,
        })?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(ExecutionError {
            message: t!("elasticsearch.error.too_large").into_owned(),
            dispatched: true,
        });
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let formatted = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or(text);
    Ok(HttpResponse {
        code,
        body: formatted,
        headers,
    })
}

#[cfg(test)]
mod tests {
    use super::{Config, client, endpoint};
    use std::io;

    #[test]
    fn an_invalid_ca_fails_before_sending_a_request() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("ca.pem");
        let mut config = Config {
            ca_file: file.display().to_string(),
            ..Config::default()
        };
        let https = endpoint("https://example.test", "/").unwrap();
        assert!(client(&config, &https).is_err());
        std::fs::write(&file, "not a certificate")?;
        assert!(client(&config, &https).is_err());
        assert!(client(&config, &endpoint("http://localhost", "/").unwrap()).is_err());
        config.ca_file = "relative.pem".into();
        assert!(client(&config, &https).is_err());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn https_needs_the_selected_root() -> Result<(), Box<dyn std::error::Error>> {
        use super::execute;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
        use std::time::Duration;
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let dir = tempfile::tempdir()?;
        // Generate a short-lived self-signed server certificate. No test key lives in the repo.
        let generated = std::process::Command::new("openssl")
            .current_dir(dir.path())
            .args([
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-nodes",
                "-days",
                "1",
                "-keyout",
                "key.pem",
                "-out",
                "server.pem",
                "-subj",
                "/CN=localhost",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-addext",
                "basicConstraints=critical,CA:FALSE",
            ])
            .output()?;
        assert!(
            generated.status.success(),
            "{}",
            String::from_utf8_lossy(&generated.stderr)
        );
        let certificate = dir.path().join("server.pem");
        let server = rustls::ServerConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from_pem_file(&certificate)?],
            PrivateKeyDer::from_pem_file(dir.path().join("key.pem"))?,
        )?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let mut config = Config {
            url: format!("https://{}", listener.local_addr()?),
            ..Config::default()
        };
        let worker = std::thread::spawn(move || -> io::Result<()> {
            let server = std::sync::Arc::new(server);
            for _ in 0..2 {
                let (socket, _) = listener.accept()?;
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                let connection = rustls::ServerConnection::new(std::sync::Arc::clone(&server))
                    .map_err(io::Error::other)?;
                let mut stream = rustls::StreamOwned::new(connection, socket);
                let mut header = [0; 4];
                if stream.read_exact(&mut header).is_ok() {
                    assert_eq!(&header, b"GET ");
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")?;
                    stream.flush()?;
                }
            }
            Ok(())
        });
        assert!(execute(&config, None, reqwest::Method::GET, "/", "").is_err());
        config.ca_file = certificate.display().to_string();
        assert_eq!(
            execute(&config, None, reqwest::Method::GET, "/", "")?.code,
            200
        );
        worker.join().unwrap()?;
        Ok(())
    }
}
