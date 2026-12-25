//! Where the values of targets are kept: in the project, in a file of this computer beside the
//! preferences, and in the credential store of the system.

use super::{Local, Saved, Target};
use crate::{credentials, workspace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::{Arc, Mutex, PoisonError};

const SERVICE: &str = "neruvik-run-targets";

/// The credential store. Tests keep secrets in memory and never touch the person's own.
#[derive(Clone, Debug, Default)]
pub(crate) enum Secrets {
    #[cfg_attr(not(test), default)]
    #[cfg_attr(test, expect(dead_code, reason = "tests keep secrets in memory"))]
    System,
    #[cfg(test)]
    #[default]
    Refused,
    #[cfg(test)]
    Memory(Arc<Mutex<BTreeMap<String, String>>>),
}

/// The name of a secret in the credential store.
fn account(root: &Path, target: &str, field: &str) -> String {
    format!("{}\n{target}\n{field}", root.display())
}

impl Secrets {
    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        Self::Memory(Arc::default())
    }

    /// # Errors
    /// Fails when the store has no such secret or refuses it.
    pub(crate) fn read(&self, root: &Path, target: &str, field: &str) -> Result<String, String> {
        let account = account(root, target, field);
        match self {
            Self::System => credentials::entry(SERVICE, &account)?
                .get_password()
                .map_err(|error| t!("credentials.error.store", error = error).into_owned()),
            #[cfg(test)]
            Self::Refused => Err("no store in this test".into()),
            #[cfg(test)]
            Self::Memory(kept) => kept
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&account)
                .cloned()
                .ok_or_else(|| "not set".into()),
        }
    }

    /// Keeps a secret, or removes it without one.
    ///
    /// # Errors
    /// Fails when the store refuses it.
    pub(crate) fn write(
        &self,
        root: &Path,
        target: &str,
        field: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let account = account(root, target, field);
        match self {
            Self::System => {
                let entry = credentials::entry(SERVICE, &account)?;
                let done = match value {
                    Some(value) => entry.set_password(value),
                    None => entry.delete_credential(),
                };
                match done {
                    Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                    Err(error) => Err(t!("credentials.error.store", error = error).into_owned()),
                }
            }
            #[cfg(test)]
            Self::Refused => Err("no store in this test".into()),
            #[cfg(test)]
            Self::Memory(kept) => {
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                match value {
                    Some(value) => kept.insert(account, value.into()),
                    None => kept.remove(&account),
                };
                Ok(())
            }
        }
    }
}

/// The values of this computer, by project and target.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct File {
    projects: BTreeMap<String, BTreeMap<String, Local>>,
}

/// Reads and writes what is kept on this computer.
#[derive(Clone, Debug, Default)]
pub(crate) struct Storage {
    /// None keeps nothing, as the preferences without a file.
    path: Option<PathBuf>,
    pub secrets: Secrets,
}

impl Storage {
    /// Beside the preferences.
    pub(crate) fn beside(preferences: Option<&Path>) -> Self {
        Self {
            path: preferences.map(|path| path.with_file_name("run-targets.json")),
            secrets: Secrets::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn in_memory(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            secrets: Secrets::in_memory(),
        }
    }

    /// The targets of a project with the values of this computer.
    pub(crate) fn load(&self, root: &Path, saved: &[Saved]) -> Vec<Target> {
        let file: File = self
            .path
            .as_deref()
            .and_then(|path| workspace::read_json(path).ok())
            .unwrap_or_default();
        let values = file.projects.get(&*root.to_string_lossy());
        let local = |saved: &Saved| values.and_then(|values| values.get(&saved.id)).cloned();
        let load = |saved: &Saved| Target {
            local: local(saved).unwrap_or_default(),
            saved: saved.clone(),
        };
        saved.iter().map(load).collect()
    }

    /// Keeps the values of this computer for the targets of a project. Those of targets that are
    /// gone are removed.
    ///
    /// # Errors
    /// Fails when the file cannot be read or written, or there is none for values to keep.
    pub(crate) fn save(&self, root: &Path, targets: &[Target]) -> Result<(), String> {
        let kept: BTreeMap<String, Local> = targets
            .iter()
            .filter(|target| target.local != Local::default())
            .map(|target| (target.saved.id.clone(), target.local.clone()))
            .collect();
        let Some(path) = &self.path else {
            return if kept.is_empty() {
                Ok(())
            } else {
                Err(t!("targets.error.no_preferences").into_owned())
            };
        };
        let mut file: File = workspace::read_json(path).map_err(|error| error.to_string())?;
        let project = root.to_string_lossy().into_owned();
        if file.projects.get(&project).unwrap_or(&BTreeMap::new()) == &kept {
            return Ok(());
        }
        if kept.is_empty() {
            file.projects.remove(&project);
        } else {
            file.projects.insert(project, kept);
        }
        workspace::write_json(path, &file).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_of_this_computer_are_kept_by_project_and_target() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::in_memory(directory.path().join("run-targets.json"));
        let (first, second) = (Path::new("/first"), Path::new("/second"));
        let mut target = Target::default();
        target.saved.id = "build".into();
        target.saved.settings = BTreeMap::from([("user".into(), "shared".into())]);
        target.local.values = BTreeMap::from([("host".into(), "own.example".into())]);
        let saved = [target.saved.clone()];
        storage.save(first, std::slice::from_ref(&target)).unwrap();
        storage.save(second, &[]).unwrap();
        assert_eq!(storage.load(first, &saved), [target.clone()]);
        assert_eq!(storage.load(second, &saved)[0].local, Local::default());
        let settings = target.settings();
        assert_eq!(
            (&*settings["user"], &*settings["host"]),
            ("shared", "own.example")
        );
        storage.save(first, &[]).unwrap();
        assert_eq!(storage.load(first, &saved)[0].local, Local::default());
    }

    #[test]
    fn a_target_keeps_what_this_version_does_not_know() {
        let text = r#"{"id":"a","name":"A","plugin":"p","kind":"k","kind_name":"K",
            "settings":{"future":"1"},"color":{"dark":true}}"#;
        let saved: Saved = serde_json::from_str(text).unwrap();
        let written = serde_json::to_value(&saved).unwrap();
        assert_eq!(
            written,
            serde_json::from_str::<serde_json::Value>(text).unwrap()
        );
    }
}
