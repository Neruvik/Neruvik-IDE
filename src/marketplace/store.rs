use super::catalog::{Catalog, Format, Release, Source, hex};
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest as _, Sha256};
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) const DEFAULT_HOURS: u32 = 6;

#[derive(Clone, Debug)]
pub(super) struct Subscription {
    pub id: i64,
    pub source: Source,
    pub etag: Option<String>,
    pub modified: Option<String>,
    pub checked: i64,
    pub has_catalog: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize, Serialize)]
pub(super) struct Package {
    pub subscription: i64,
    pub source: Source,
    pub release: Release,
}

impl Package {
    pub fn same_source(&self, other: &Self) -> bool {
        self.subscription == other.subscription
            && self.source.public_key == other.source.public_key
            && self.source.catalog == other.source.catalog
            && self.release.publisher == other.release.publisher
            && self.release.id == other.release.id
            && self.release.format == other.release.format
    }

    pub fn newer_than(&self, other: &Self) -> bool {
        self.release
            .version
            .cmp_precedence(&other.release.version)
            .is_gt()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Installation {
    pub package: Package,
    pub previous: Option<Package>,
    disabled: bool,
    /// The SHA-256 of the package that the person allowed to run.
    allowed: Option<String>,
}

/// Whether an installed plugin runs in the projects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Permit {
    On,
    Off,
    /// The person was not asked about this version yet.
    Waiting,
}

impl Installation {
    /// An update is another program, so the consent for the version before does not count.
    pub fn permit(&self) -> Permit {
        if self.allowed.as_ref() != Some(&self.package.release.sha256) {
            Permit::Waiting
        } else if self.disabled {
            Permit::Off
        } else {
            Permit::On
        }
    }
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub hours: u32,
    pub sources: Vec<Subscription>,
    pub releases: Vec<Package>,
    pub installed: Vec<Installation>,
}

impl Snapshot {
    pub fn updates(&self) -> std::collections::BTreeMap<&str, &semver::Version> {
        let mut updates = std::collections::BTreeMap::new();
        for installed in &self.installed {
            if let Some(release) = self
                .releases
                .iter()
                .filter(|candidate| {
                    candidate.same_source(&installed.package)
                        && candidate.newer_than(&installed.package)
                        && candidate.release.compatibility().is_ok()
                })
                .map(|candidate| &candidate.release)
                .max_by(|first, second| first.version.cmp_precedence(&second.version))
            {
                updates.insert(release.id.as_str(), &release.version);
            }
        }
        updates
    }
}

pub(super) struct Store(Connection);

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        create_directory(path.parent().ok_or("Missing marketplace directory")?)?;
        let mut db = Connection::open(path).map_err(sql)?;
        db.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(sql)?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS settings (
               id INTEGER PRIMARY KEY CHECK (id = 1), hours INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS source (
               id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE NOT NULL, definition TEXT NOT NULL,
               etag TEXT, modified TEXT, checked INTEGER NOT NULL DEFAULT 0, error TEXT,
               revision INTEGER, digest TEXT
             );
             CREATE TABLE IF NOT EXISTS release (
               source INTEGER NOT NULL REFERENCES source(id) ON DELETE CASCADE,
               definition TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS plugin (
               id TEXT PRIMARY KEY, current TEXT NOT NULL, previous TEXT,
               disabled INTEGER NOT NULL DEFAULT 0, allowed TEXT
             );",
        )
        .map_err(sql)?;
        adopt_project_installations(&mut db)?;
        Ok(Self(db))
    }

    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let transaction = self.0.unchecked_transaction().map_err(sql)?;
        let sources = self.sources()?;
        let mut query = self
            .0
            .prepare("SELECT source, definition FROM release ORDER BY source")
            .map_err(sql)?;
        let rows = query
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sql)?;
        let mut releases = Vec::new();
        for row in rows {
            let (id, definition) = row.map_err(sql)?;
            let Some(source) = sources.iter().find(|source| source.id == id) else {
                continue;
            };
            releases.push(Package {
                subscription: id,
                source: source.source.clone(),
                release: decode(&definition)?,
            });
        }
        let installed = self.installations()?;
        let hours = self.hours()?;
        drop(query);
        transaction.commit().map_err(sql)?;
        Ok(Snapshot {
            hours,
            sources,
            releases,
            installed,
        })
    }

    pub fn sources(&self) -> Result<Vec<Subscription>, String> {
        let mut query = self
            .0
            .prepare(
                "SELECT id, definition, etag, modified, checked, revision IS NOT NULL, error
             FROM source ORDER BY name",
            )
            .map_err(sql)?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, String>(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .map_err(sql)?;
        rows.map(|row| {
            let (id, definition, etag, modified, checked, has_catalog, error) = row.map_err(sql)?;
            Ok(Subscription {
                id,
                source: decode(&definition)?,
                etag,
                modified,
                checked,
                has_catalog,
                error,
            })
        })
        .collect()
    }

    pub fn subscribe(&self, source: &Source) -> Result<i64, String> {
        source.validate()?;
        self.0
            .execute(
                "INSERT INTO source(name, definition) VALUES (?1, ?2)",
                params![source.name, encode(source)?],
            )
            .map_err(sql)?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn unsubscribe(&self, id: i64) -> Result<(), String> {
        self.0
            .execute("DELETE FROM source WHERE id = ?1", [id])
            .map_err(sql)?;
        Ok(())
    }

    pub fn refresh_due(&self, id: i64) -> Result<(), String> {
        self.0
            .execute("UPDATE source SET checked = 0 WHERE id = ?1", [id])
            .map_err(sql)?;
        Ok(())
    }

    pub fn checked(&self, id: i64, error: Option<&str>) -> Result<(), String> {
        self.0
            .execute(
                "UPDATE source SET checked = ?2, error = ?3 WHERE id = ?1",
                params![id, now(), error],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn replace(
        &mut self,
        id: i64,
        catalog: &Catalog,
        etag: Option<&str>,
        modified: Option<&str>,
    ) -> Result<(), String> {
        let fingerprint = hex(&Sha256::digest(encode(catalog)?));
        let tx = self.0.transaction().map_err(sql)?;
        let previous: Option<(u32, String)> = tx
            .query_row(
                "SELECT revision, digest FROM source WHERE id = ?1 AND revision IS NOT NULL",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(sql)?;
        if previous.is_some_and(|(revision, digest)| {
            catalog.revision < revision || (catalog.revision == revision && fingerprint != digest)
        }) {
            return Err(t!("marketplace.error.catalog_revision").into_owned());
        }
        tx.execute("DELETE FROM release WHERE source = ?1", [id])
            .map_err(sql)?;
        {
            let mut insert = tx
                .prepare("INSERT INTO release(source, definition) VALUES(?1, ?2)")
                .map_err(sql)?;
            for release in &catalog.releases {
                insert.execute(params![id, encode(release)?]).map_err(sql)?;
            }
        }
        tx.execute(
            "UPDATE source SET etag = ?2, modified = ?3, checked = ?4, error = NULL,
             revision = ?5, digest = ?6 WHERE id = ?1",
            params![id, etag, modified, now(), catalog.revision, fingerprint],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)
    }

    pub fn hours(&self) -> Result<u32, String> {
        self.0
            .query_row("SELECT hours FROM settings WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map(|hours| hours.unwrap_or(DEFAULT_HOURS))
            .map_err(sql)
    }

    pub fn set_hours(&self, hours: u32) -> Result<(), String> {
        self.0
            .execute(
                "INSERT INTO settings (id, hours) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET hours = excluded.hours",
                [hours],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn installations(&self) -> Result<Vec<Installation>, String> {
        let mut query = self
            .0
            .prepare("SELECT current, previous, disabled, allowed FROM plugin ORDER BY id")
            .map_err(sql)?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get(2)?,
                    row.get(3)?,
                ))
            })
            .map_err(sql)?;
        rows.map(|row| {
            let (current, previous, disabled, allowed) = row.map_err(sql)?;
            Ok(Installation {
                package: decode(&current)?,
                previous: previous.as_deref().map(decode).transpose()?,
                disabled,
                allowed,
            })
        })
        .collect()
    }

    pub fn save_package(&self, package: &Package) -> Result<(), String> {
        let transaction = self.0.unchecked_transaction().map_err(sql)?;
        self.validate_upgrade(package)?;
        transaction
            .execute(
                "INSERT INTO plugin(id, current) VALUES(?1, ?2)
             ON CONFLICT(id) DO UPDATE SET previous = current, current = excluded.current",
                params![package.release.id, encode(package)?],
            )
            .map_err(sql)?;
        transaction.commit().map_err(sql)
    }

    pub fn validate_upgrade(&self, package: &Package) -> Result<(), String> {
        if let Some(installed) = self
            .installations()?
            .into_iter()
            .find(|installed| installed.package.release.id == package.release.id)
        {
            let old = &installed.package;
            if !package.same_source(old) {
                return Err(t!("marketplace.error.conflict").into_owned());
            }
            if !package.newer_than(old) {
                return Err(t!("marketplace.error.version").into_owned());
            }
        }
        Ok(())
    }

    pub fn rollback(&self, plugin: &str, expected: &Package) -> Result<(), String> {
        let changed = self
            .0
            .execute(
                "UPDATE plugin SET current = previous, previous = current
             WHERE id = ?1 AND previous = ?2",
                params![plugin, encode(expected)?],
            )
            .map_err(sql)?;
        if changed == 0 {
            return Err(t!("marketplace.error.rollback").into_owned());
        }
        Ok(())
    }

    pub fn remove(&self, plugin: &str) -> Result<(), String> {
        self.0
            .execute("DELETE FROM plugin WHERE id = ?1", [plugin])
            .map_err(sql)?;
        Ok(())
    }

    /// Turns a plugin on. `sha256` is the package that the person saw and allowed to run.
    ///
    /// One VS Code extension runs at a time, so turning one on turns the others off.
    pub fn allow(&self, plugin: &str, sha256: &str) -> Result<(), String> {
        let transaction = self.0.unchecked_transaction().map_err(sql)?;
        let installed = self.installations()?;
        let chosen = installed
            .iter()
            .map(|entry| &entry.package.release)
            .find(|release| release.id == plugin && release.sha256 == sha256)
            .ok_or_else(|| t!("marketplace.error.expired").into_owned())?;
        if chosen.format == Format::Vsix {
            for other in &installed {
                let release = &other.package.release;
                if release.format == Format::Vsix && release.id != plugin {
                    self.disable(&release.id)?;
                }
            }
        }
        transaction
            .execute(
                "UPDATE plugin SET disabled = 0, allowed = ?2 WHERE id = ?1",
                [plugin, sha256],
            )
            .map_err(sql)?;
        transaction.commit().map_err(sql)
    }

    pub fn disable(&self, plugin: &str) -> Result<(), String> {
        self.0
            .execute("UPDATE plugin SET disabled = 1 WHERE id = ?1", [plugin])
            .map_err(sql)?;
        Ok(())
    }
}

/// Takes over the installations from when each project had its own. A plugin keeps the version
/// from the project where it was installed last, and the person is asked before it runs.
fn adopt_project_installations(db: &mut Connection) -> Result<(), String> {
    // The catalogs are refreshed over a connection of their own.
    let transaction = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    let old = transaction
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'installation'",
            [],
            |_| Ok(()),
        )
        .optional()
        .map_err(sql)?;
    if old.is_some() {
        transaction
            .execute_batch(
                "INSERT OR IGNORE INTO plugin(id, current, previous)
                   SELECT plugin, current, previous FROM installation ORDER BY rowid DESC;
                 DROP TABLE installation;",
            )
            .map_err(sql)?;
    }
    transaction.commit().map_err(sql)
}

fn create_directory(directory: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.recursive(true).create(directory).map_err(io_error)
}

pub(super) fn now() -> i64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    i64::try_from(seconds).unwrap_or(i64::MAX)
}

#[expect(clippy::needless_pass_by_value, reason = "adapter for Result::map_err")]
pub(super) fn sql(error: rusqlite::Error) -> String {
    error.to_string()
}

fn encode(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| error.to_string())
}

fn decode<T: DeserializeOwned>(data: &str) -> Result<T, String> {
    serde_json::from_str(data).map_err(|error| error.to_string())
}

#[expect(clippy::needless_pass_by_value, reason = "adapter for Result::map_err")]
pub(super) fn io_error(error: io::Error) -> String {
    error.to_string()
}
