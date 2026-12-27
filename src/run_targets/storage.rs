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

    /// Keeps the values of this computer that changed since `before`, and removes those of targets
    /// that were there then and are not in `targets`. Everything else in the file stays: a target
    /// can be missing in the project's file only for now, such as on another branch, and another
    /// window can have written meanwhile.
    ///
    /// # Errors
    /// Fails when the file cannot be read or written, or there is none for values to keep.
    pub(crate) fn save(
        &self,
        root: &Path,
        before: &[Target],
        targets: &[Target],
    ) -> Result<(), String> {
        let find = |list: &'_ [Target], id: &str| list.iter().position(|it| it.saved.id == id);
        let changed: Vec<&Target> = targets
            .iter()
            .filter(|target| {
                let old = find(before, &target.saved.id).map(|at| &before[at].local);
                old.unwrap_or(&Local::default()) != &target.local
            })
            .collect();
        let gone: Vec<&Target> = before
            .iter()
            .filter(|old| find(targets, &old.saved.id).is_none())
            .collect();
        if changed.is_empty() && gone.is_empty() {
            return Ok(());
        }
        let Some(path) = &self.path else {
            return if changed.is_empty() {
                Ok(())
            } else {
                Err(t!("targets.error.no_preferences").into_owned())
            };
        };
        let mut file: File = workspace::read_json(path).map_err(|error| error.to_string())?;
        let project = root.to_string_lossy().into_owned();
        let kept = file.projects.entry(project.clone()).or_default();
        for old in gone {
            kept.remove(&old.saved.id);
        }
        for target in changed {
            let id = &target.saved.id;
            if target.local == Local::default() {
                kept.remove(id);
            } else {
                kept.insert(id.clone(), target.local.clone());
            }
        }
        if kept.is_empty() {
            file.projects.remove(&project);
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
        let targets = std::slice::from_ref(&target);
        storage.save(first, &[], targets).unwrap();
        storage.save(second, &[], &[]).unwrap();
        assert_eq!(storage.load(first, &saved), [target.clone()]);
        assert_eq!(storage.load(second, &saved)[0].local, Local::default());
        let settings = target.settings();
        assert_eq!(
            (&*settings["user"], &*settings["host"]),
            ("shared", "own.example")
        );
        storage.save(first, targets, &[]).unwrap();
        assert_eq!(storage.load(first, &saved)[0].local, Local::default());
    }

    #[test]
    fn only_what_changed_here_is_written_and_only_what_was_deleted_goes() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::in_memory(directory.path().join("run-targets.json"));
        let root = Path::new("/project");
        let target = |id: &str, host: &str| {
            let mut target = Target::default();
            target.saved.id = id.into();
            target.local.values = BTreeMap::from([("host".into(), host.into())]);
            target
        };
        let hosts = |ids: [&str; 3]| {
            let saved = ids.map(|id| target(id, "").saved);
            let targets = storage.load(root, &saved);
            targets
                .into_iter()
                .map(|mut target| target.local.values.remove("host").unwrap_or_default())
                .collect::<Vec<_>>()
        };
        let all = ["a", "b", "c"];
        let both = [target("a", "one"), target("b", "two")];
        storage.save(root, &[], &both).unwrap();
        // On another branch the project's file has none of them.
        storage.save(root, &[], &[target("c", "three")]).unwrap();
        assert_eq!(hosts(all), ["one", "two", "three"]);
        // Another window has written since this one read them.
        storage
            .save(root, &both, &[target("a", "new"), both[1].clone()])
            .unwrap();
        storage
            .save(root, &both, &[both[0].clone(), target("b", "other")])
            .unwrap();
        assert_eq!(hosts(all), ["new", "other", "three"]);
        storage.save(root, &both, &both[1..]).unwrap();
        assert_eq!(hosts(all), ["", "other", "three"]);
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
