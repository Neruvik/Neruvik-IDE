//! Shared wire types and bounded stdio framing for native integration plugins.
use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;

pub mod debuggers;
pub mod elastic;
pub mod frame;
pub mod paths;
pub mod targets;
pub mod ui;

use elastic::Config;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const VERSION: u32 = 1;
pub const ELASTIC_ID: &str = "neruvik.elasticsearch";
pub const EXECUTE: &str = "elasticsearch/execute";
pub const MAX_IN_FLIGHT: usize = 4;
pub const INCOMPATIBLE: i32 = -32001;
pub const EXECUTION: i32 = -32002;
pub const BUSY: i32 = -32003;
pub const NOT_INITIALIZED: i32 = -32004;
pub const OUTCOME_UNKNOWN: i32 = -32005;

/// The metadata the host reads before starting a native worker.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub protocol_version: u32,
    pub capabilities: Vec<String>,
    pub executable: String,
    /// Permissions requested from the trusted registration for this plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<Permission>,
    /// Required plugins and their compatible package versions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<Dependency>,
}

/// Access declared by a native plugin. The operating system still applies the local user's permissions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Network,
    WorkspaceRead,
    WorkspaceWrite,
    ConnectionCredentials,
}

/// A required native plugin, identified by its registered ID.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub id: String,
    /// A semantic version requirement evaluated against the installed package version.
    pub version: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Initialize {
    #[serde(flatten)]
    pub identity: Identity,
    pub locale: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Identity {
    pub id: String,
    pub protocol_version: u32,
    pub capabilities: Vec<String>,
}

impl Identity {
    pub fn elastic() -> Self {
        Self {
            id: ELASTIC_ID.into(),
            protocol_version: VERSION,
            capabilities: vec![
                EXECUTE.into(),
                ui::CAPABILITY.into(),
                elastic::WORKSPACE_CAPABILITY.into(),
            ],
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct Execute<'a> {
    pub config: Config,
    /// An IDE-selected local setting, separate from the saved project configuration.
    pub trusted_ca: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    pub method: String,
    pub path: Cow<'a, str>,
    pub body: Cow<'a, str>,
}

impl<'a> Execute<'a> {
    pub fn new(
        config: &Config,
        secret: Option<&str>,
        method: &http::Method,
        path: &'a str,
        body: &'a str,
    ) -> Self {
        let trusted_ca = config.ca_file.clone();
        let secret = (config.auth != elastic::Auth::None)
            .then_some(secret)
            .flatten()
            .map(str::to_owned);
        Self {
            config: config.clone(),
            trusted_ca,
            secret,
            method: method.to_string(),
            path: Cow::Borrowed(path),
            body: Cow::Borrowed(body),
        }
    }
}

#[derive(Deserialize)]
pub struct Call {
    pub jsonrpc: String,
    pub id: Option<u64>,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Deserialize, Serialize)]
pub struct Cancel {
    pub id: u64,
}

#[derive(Deserialize, Serialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
}

#[derive(Deserialize)]
pub struct Reply {
    pub jsonrpc: String,
    pub id: u64,
    #[serde(flatten)]
    pub payload: ReplyPayload,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplyPayload {
    Result(serde_json::Value),
    Error(RpcError),
}

/// # Errors
/// Returns an error when the request exceeds the frame limit or cannot be written.
pub fn write_call(
    output: &mut impl std::io::Write,
    id: Option<u64>,
    method: &str,
    params: Option<&impl Serialize>,
) -> std::io::Result<()> {
    #[derive(Serialize)]
    struct Request<'a, T> {
        jsonrpc: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        method: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        params: Option<&'a T>,
    }
    frame::write(
        output,
        &Request {
            jsonrpc: "2.0",
            id,
            method,
            params,
        },
    )
}

/// # Errors
/// Returns an error when the reply exceeds the frame limit or cannot be written.
pub fn write_result(
    output: &mut impl std::io::Write,
    id: u64,
    result: &impl Serialize,
) -> std::io::Result<()> {
    #[derive(Serialize)]
    struct ResultReply<'a, T> {
        jsonrpc: &'static str,
        id: u64,
        result: &'a T,
    }
    frame::write(
        output,
        &ResultReply {
            jsonrpc: "2.0",
            id,
            result,
        },
    )
}

/// # Errors
/// Returns an error when the reply cannot be written.
pub fn write_error(
    output: &mut impl std::io::Write,
    id: u64,
    code: i32,
    message: &str,
) -> std::io::Result<()> {
    #[derive(Serialize)]
    struct ErrorReply<'a> {
        jsonrpc: &'static str,
        id: u64,
        error: ErrorBody<'a>,
    }
    #[derive(Serialize)]
    struct ErrorBody<'a> {
        code: i32,
        message: &'a str,
    }
    frame::write(
        output,
        &ErrorReply {
            jsonrpc: "2.0",
            id,
            error: ErrorBody { code, message },
        },
    )
}
