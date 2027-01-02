use base64::{Engine as _, engine::general_purpose::STANDARD};
use neruvik_database::Kind;
use neruvik_plugin_api::{Dependency, Identity, Permission, VERSION, debuggers, targets, ui};
use neruvik_plugin_host::BundledPlugin;
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path};
use url::Url;

pub(super) const MAX_CATALOG: u64 = 8 * 1024 * 1024;
pub(super) const MAX_PACKAGE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SourceKind {
    #[default]
    Registry,
    Local,
    GitHubOrganization,
    GitHubUser,
    GitHubRepository,
}

/// What a person enters about a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Name,
    Location,
    Key,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    pub name: String,
    pub kind: SourceKind,
    pub catalog: String,
    pub public_key: String,
    pub authenticated: bool,
}

impl Source {
    pub fn validate(&self) -> Result<(), String> {
        self.problem().map_or(Ok(()), |(_, message)| Err(message))
    }

    /// The first field that cannot be right, and why.
    pub fn problem(&self) -> Option<(Field, String)> {
        if self.name.trim().is_empty()
            || self.name.len() > 80
            || self.name.chars().any(char::is_control)
        {
            return Some((
                Field::Name,
                t!("marketplace.error.source_name").into_owned(),
            ));
        }
        if self.kind == SourceKind::Local {
            if !Path::new(&self.catalog).is_absolute() || self.authenticated {
                let message = t!("marketplace.error.local_path").into_owned();
                return Some((Field::Location, message));
            }
        } else if let Err(message) = remote_url(&self.catalog) {
            return Some((Field::Location, message));
        }
        let key = STANDARD.decode(&self.public_key).ok();
        let right =
            key.is_some_and(|key| key.len() == 32 && STANDARD.encode(key) == self.public_key);
        (!right).then(|| (Field::Key, invalid_key()))
    }

    pub fn credential_account(&self) -> String {
        use sha2::{Digest as _, Sha256};
        hex(&Sha256::digest(format!(
            "{}\n{}\n{}",
            self.name, self.catalog, self.public_key
        )))
    }
}

fn invalid_key() -> String {
    t!("marketplace.error.key").into_owned()
}

pub(super) fn remote_url(text: &str) -> Result<Url, String> {
    let bad_url = || t!("marketplace.error.https_url").into_owned();
    let url = Url::parse(text).map_err(|_| bad_url())?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(bad_url());
    }
    Ok(url)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SignedCatalog {
    payload: String,
    signature: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    pub schema: u32,
    pub revision: u32,
    pub releases: Vec<Release>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Format {
    Vsix,
    Native,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum NativeKind {
    Elastic,
    Database(Kind),
    Sdk,
}

impl NativeKind {
    pub fn basename(self) -> &'static str {
        match self {
            Self::Elastic => "neruvik-elastic",
            Self::Database(engine) => engine.executable(),
            Self::Sdk => "neruvik-sdk-plugin",
        }
    }

    fn identity(self, release: &Release) -> Identity {
        match self {
            Self::Elastic => Identity::elastic(),
            Self::Database(engine) => engine.identity(),
            Self::Sdk => Identity {
                id: release.id.clone(),
                protocol_version: VERSION,
                capabilities: release.capabilities.clone(),
            },
        }
    }

    pub fn registration(self, release: &Release) -> BundledPlugin {
        match self {
            Self::Elastic => BundledPlugin::elastic(),
            Self::Database(engine) => crate::database::plugin::registration(engine),
            Self::Sdk => BundledPlugin::new(self.basename(), self.identity(release)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Release {
    pub id: String,
    pub publisher: String,
    pub name: String,
    pub summary: String,
    pub version: Version,
    pub format: Format,
    pub artifact: String,
    pub sha256: String,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub protocol_version: Option<u32>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<Permission>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<Dependency>,
}

impl Release {
    pub(super) fn native_kind(&self) -> Option<NativeKind> {
        if self.id == neruvik_plugin_api::ELASTIC_ID {
            return Some(NativeKind::Elastic);
        }
        if let Some(engine) = Kind::from_plugin(&self.id) {
            return Some(NativeKind::Database(engine));
        }
        (!self.id.starts_with("neruvik.") && valid_release(self)).then_some(NativeKind::Sdk)
    }

    /// Whether the plugin provides kinds of run targets.
    pub(super) fn has_run_targets(&self) -> bool {
        self.provides(targets::CAPABILITY)
    }

    /// Whether the plugin is one of the SDK with this capability.
    pub(super) fn provides(&self, wanted: &str) -> bool {
        self.format == Format::Native
            && matches!(self.native_kind(), Some(NativeKind::Sdk))
            && self
                .capabilities
                .iter()
                .any(|capability| capability == wanted)
    }

    fn native_compatible(&self, kind: NativeKind) -> bool {
        if self.platform.is_none() || self.arch.is_none() {
            return false;
        }
        if matches!(kind, NativeKind::Sdk) {
            let mut seen = BTreeSet::new();
            return self.protocol_version == Some(VERSION)
                && self.capabilities.iter().all(|capability| {
                    seen.insert(capability.as_str())
                        && (if capability == targets::CAPABILITY
                            || capability == debuggers::CAPABILITY
                        {
                            true
                        } else if capability == ui::CAPABILITY {
                            self.id.len() <= ui::MAX_ID_BYTES
                        } else if capability == ui::FIELDS_CAPABILITY {
                            // It is about the panels of the other one.
                            self.capabilities.iter().any(|name| name == ui::CAPABILITY)
                        } else {
                            self.publisher_method(capability)
                        })
                });
        }
        let identity = kind.identity(self);
        self.protocol_version == Some(identity.protocol_version)
            && self.capabilities == identity.capabilities
    }

    fn publisher_method(&self, capability: &str) -> bool {
        capability.len() <= 150
            && capability
                .split_once('/')
                .is_some_and(|(namespace, method)| {
                    namespace == self.publisher
                        && !method.is_empty()
                        && method.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                        })
                })
    }

    pub fn compatibility(&self) -> Result<(), String> {
        if self
            .platform
            .as_deref()
            .is_some_and(|os| os != std::env::consts::OS)
            || self
                .arch
                .as_deref()
                .is_some_and(|arch| arch != std::env::consts::ARCH)
        {
            return Err(t!("marketplace.error.platform").into_owned());
        }
        if self.format == Format::Vsix && !self.id.starts_with("neruvik.") {
            if self.protocol_version.is_none()
                && self.permissions.is_empty()
                && self.dependencies.is_empty()
                && self
                    .capabilities
                    .iter()
                    .all(|capability| capability == "javascript.diagnostics")
            {
                return Ok(());
            }
        } else if self.format == Format::Native
            && let Some(kind) = self.native_kind()
        {
            if self.native_compatible(kind) {
                return Ok(());
            }
            return Err(t!("marketplace.error.protocol").into_owned());
        }
        Err(t!("marketplace.error.capability").into_owned())
    }
}

pub(super) fn local_artifact(location: &str) -> Result<&Path, String> {
    let path = Path::new(location);
    if location.is_empty()
        || location.contains('\\')
        || location.contains(':')
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(t!("marketplace.error.artifact").into_owned());
    }
    Ok(path)
}

pub(super) fn verify(source: &Source, document: &[u8]) -> Result<Catalog, String> {
    let invalid = || t!("marketplace.error.catalog").into_owned();
    let signature_error = || t!("marketplace.error.signature").into_owned();
    let signed: SignedCatalog = serde_json::from_slice(document).map_err(|_| invalid())?;
    let payload = STANDARD.decode(signed.payload).map_err(|_| invalid())?;
    let signature = STANDARD
        .decode(signed.signature)
        .map_err(|_| signature_error())?;
    let public_key = STANDARD
        .decode(&source.public_key)
        .map_err(|_| invalid_key())?;
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&payload, &signature)
        .map_err(|_| signature_error())?;
    let catalog: Catalog = serde_json::from_slice(&payload).map_err(|_| invalid())?;
    if catalog.schema != 1 || catalog.revision == 0 || catalog.releases.len() > 4096 {
        return Err(invalid());
    }
    let mut keys = BTreeSet::new();
    for release in &catalog.releases {
        let version_key = (
            &release.id,
            &release.version,
            &release.platform,
            &release.arch,
        );
        if !valid_release(release) || !keys.insert(version_key) {
            return Err(invalid());
        }
        if source.kind == SourceKind::Local {
            local_artifact(&release.artifact)?;
        } else {
            remote_url(&release.artifact)?;
        }
    }
    Ok(catalog)
}

fn valid_release(release: &Release) -> bool {
    let identifier = |value: &str| {
        !value.is_empty()
            && value.len() <= 150
            && value
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'))
            && value.split('.').all(|segment| !segment.is_empty())
    };
    identifier(&release.id)
        && identifier(&release.publisher)
        && release.id.starts_with(&format!("{}.", release.publisher))
        && !release.name.trim().is_empty()
        && release.name.len() <= 160
        && release.summary.len() <= 1024
        && release.sha256.len() == 64
        && release
            .sha256
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'f' | b'0'..=b'9'))
        && release.capabilities.len() <= 32
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut result, "{byte:02x}");
    }
    result
}
