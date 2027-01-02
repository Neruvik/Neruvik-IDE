// Use the shared catalog with rust-i18n's default (unminified) keys.
use neruvik_locales::_rust_i18n_try_translate;
use rust_i18n::_tr as _rust_i18n_t;
#[macro_use]
extern crate rust_i18n;

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
pub mod driver;
#[cfg(feature = "mysql")]
mod mysql;
#[cfg(feature = "postgres")]
mod postgres;
pub mod protocol;
#[cfg(feature = "sqlite")]
pub mod sqlite;
#[cfg(feature = "worker")]
pub mod worker;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Postgres,
    Mysql,
    Sqlite,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::Mysql => "MySQL / MariaDB",
            Self::Sqlite => "SQLite",
        }
    }

    pub fn tables(self) -> &'static str {
        match self {
            Self::Postgres => {
                "SELECT table_schema, table_name FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1, 2"
            }
            Self::Mysql => {
                "SELECT table_name AS name FROM information_schema.tables WHERE table_schema = DATABASE() ORDER BY 1"
            }
            Self::Sqlite => {
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY 1"
            }
        }
    }
}

/// Encryption of a server connection, named after `psql`'s `sslmode`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Tls {
    Disable,
    /// Encrypted when the server offers it, without checking its certificate.
    #[default]
    Prefer,
    /// Always encrypted, without checking the certificate.
    Require,
    /// Encrypted, with the certificate checked against public authorities and the host name.
    VerifyFull,
}

impl Tls {
    pub const ALL: [Self; 4] = [Self::Disable, Self::Prefer, Self::Require, Self::VerifyFull];

    /// The mode a libpq `sslmode` asks for. `verify-ca` checks more here, against the
    /// public authorities and the host name, so a private CA fails instead of passing.
    pub fn from_pgsslmode(mode: Option<&str>) -> Self {
        match mode.map(str::trim) {
            Some("disable") => Self::Disable,
            Some("require") => Self::Require,
            Some("verify-ca" | "verify-full") => Self::VerifyFull,
            _ => Self::Prefer,
        }
    }

    pub fn title(self) -> Cow<'static, str> {
        match self {
            Self::Disable => t!("database.tls.disable"),
            Self::Prefer => t!("database.tls.prefer"),
            Self::Require => t!("database.tls.require"),
            Self::VerifyFull => t!("database.tls.verify_full"),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Source {
    pub name: String,
    pub kind: Kind,
    pub host: String,
    pub port: String,
    pub user: String,
    pub database: String,
    pub path: String,
    /// Missing in sources saved before the encryption setting existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<Tls>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

impl Source {
    /// The encryption of the connection. A PostgreSQL source saved without one keeps
    /// following `PGSSLMODE`, which `psql` read for it, and `prefer` without it.
    pub fn encryption(&self) -> Tls {
        self.tls.unwrap_or_else(|| match self.kind {
            Kind::Postgres => Tls::from_pgsslmode(std::env::var("PGSSLMODE").ok().as_deref()),
            Kind::Mysql | Kind::Sqlite => Tls::Prefer,
        })
    }
}

/// A version string shortened to its number.
pub fn short_version(value: &str) -> Option<String> {
    let value = value.trim();
    let short = value
        .split_whitespace()
        .find(|word| word.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or(value)
        .trim_end_matches(',');
    (!short.is_empty()).then(|| short.to_owned())
}

/// Open the selected driver. Resolve credentials only for an enabled server driver.
///
/// # Errors
/// Returns an error when this build excludes the driver or connection setup fails.
pub fn open(
    root: &std::path::Path,
    source: &Source,
    password: impl FnOnce() -> Option<String>,
) -> Result<Box<dyn driver::Connection>, String> {
    #[cfg(not(feature = "sqlite"))]
    let _ = root;
    #[cfg(not(any(feature = "postgres", feature = "mysql")))]
    let _ = password;
    match source.kind {
        #[cfg(feature = "sqlite")]
        Kind::Sqlite => Ok(Box::new(sqlite::Sqlite::open(root, &source.path)?)),
        #[cfg(feature = "postgres")]
        Kind::Postgres => Ok(Box::new(postgres::Postgres::connect(
            source,
            password().as_deref(),
        )?)),
        #[cfg(feature = "mysql")]
        Kind::Mysql => Ok(Box::new(mysql::Mysql::connect(
            source,
            password().as_deref(),
        )?)),
        #[cfg(not(all(feature = "sqlite", feature = "mysql", feature = "postgres")))]
        kind => Err(t!("database.error.driver_disabled", driver = kind.title()).into_owned()),
    }
}
