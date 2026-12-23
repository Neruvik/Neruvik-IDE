use neruvik_plugin_api::Manifest;
use semver::{Version, VersionReq};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::{BundledPlugin, Error, ManifestError};

const MAX_MANIFEST: u64 = 8 * 1024;

pub(super) struct Installation {
    pub executable: PathBuf,
    pub manifest: Manifest,
}

impl Installation {
    pub fn load(
        bin_directory: &Path,
        plugin: &BundledPlugin,
        dependencies: &[BundledPlugin],
    ) -> Result<Self, Error> {
        let root = dunce::canonicalize(bin_directory).map_err(|_| Error::Missing)?;
        let installation = Self::read(&root, plugin)?;
        if !installation.manifest.dependencies.is_empty() {
            let mut registered = BTreeMap::new();
            for entry in dependencies {
                if entry.identity.id == plugin.identity.id
                    || registered
                        .insert(entry.identity.id.as_str(), entry)
                        .is_some()
                {
                    return Err(Error::Installation);
                }
            }
            let mut graph = DependencyGraph {
                root: &root,
                registered,
                visiting: BTreeSet::from([plugin.identity.id.as_str()]),
                resolved: BTreeMap::new(),
            };
            graph.validate(&installation.manifest)?;
        }
        Ok(installation)
    }

    fn read(root: &Path, plugin: &BundledPlugin) -> Result<Self, Error> {
        let basename = plugin.basename;
        if basename.is_empty()
            || !basename
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(Error::Installation);
        }
        let manifest_path = manifest_path(root, &format!("{basename}.json"))?;
        let mut bytes = Vec::new();
        std::fs::File::open(manifest_path)
            .and_then(|file| file.take(MAX_MANIFEST + 1).read_to_end(&mut bytes))
            .map_err(|_| Error::Installation)?;
        if bytes.len() as u64 > MAX_MANIFEST {
            return Err(Error::Installation);
        }
        let manifest: Manifest =
            serde_json::from_slice(&bytes).map_err(|_| ManifestError::Invalid)?;
        let expected = &plugin.identity;
        if manifest.id != expected.id
            || manifest.protocol_version != expected.protocol_version
            || manifest.capabilities != expected.capabilities
        {
            return Err(Error::Incompatible);
        }
        let mut permissions = BTreeSet::new();
        for permission in &manifest.permissions {
            if !plugin.permissions.contains(permission) {
                return Err(ManifestError::PermissionNotAllowed.into());
            }
            if !permissions.insert(permission) {
                return Err(ManifestError::Invalid.into());
            }
        }
        // Exactly one approved slot and one fixed launcher for this ID.
        let executable_name = format!("{basename}{}", std::env::consts::EXE_SUFFIX);
        if manifest.executable != executable_name || manifest.version.trim().is_empty() {
            return Err(Error::Installation);
        }
        let executable = within(root, &executable_name)?;
        Ok(Self {
            executable,
            manifest,
        })
    }
}

struct DependencyGraph<'registry> {
    root: &'registry Path,
    registered: BTreeMap<&'registry str, &'registry BundledPlugin>,
    visiting: BTreeSet<&'registry str>,
    resolved: BTreeMap<&'registry str, Version>,
}

impl DependencyGraph<'_> {
    fn validate(&mut self, manifest: &Manifest) -> Result<(), Error> {
        let mut declared = BTreeSet::new();
        for dependency in &manifest.dependencies {
            if dependency.id.is_empty() || !declared.insert(&dependency.id) {
                return Err(ManifestError::Invalid.into());
            }
            let requirement =
                VersionReq::parse(&dependency.version).map_err(|_| ManifestError::Invalid)?;
            let id = dependency.id.as_str();
            if self.visiting.contains(id) {
                return Err(ManifestError::DependencyCycle.into());
            }
            if let Some(version) = self.resolved.get(id) {
                if !requirement.matches(version) {
                    return Err(ManifestError::DependencyVersion.into());
                }
                continue;
            }
            let (&id, &plugin) = self
                .registered
                .get_key_value(id)
                .ok_or(ManifestError::MissingDependency)?;
            let installation = Installation::read(self.root, plugin).map_err(|error| {
                if error == Error::Missing {
                    ManifestError::MissingDependency.into()
                } else {
                    error
                }
            })?;
            let version = Version::parse(&installation.manifest.version)
                .map_err(|_| ManifestError::DependencyVersion)?;
            if !requirement.matches(&version) {
                return Err(ManifestError::DependencyVersion.into());
            }
            self.visiting.insert(id);
            self.validate(&installation.manifest)?;
            self.visiting.remove(id);
            self.resolved.insert(id, version);
        }
        Ok(())
    }
}

fn manifest_path(root: &Path, name: &str) -> Result<PathBuf, Error> {
    #[cfg(target_os = "macos")]
    if root.ends_with("Contents/MacOS")
        && let Some(contents) = root.parent()
        && contents.parent().and_then(Path::extension) == Some(std::ffi::OsStr::new("app"))
    {
        match within(&contents.join("Resources"), name) {
            Err(Error::Missing) => {}
            result => return result,
        }
    }
    within(root, name)
}

fn within(root: &Path, name: &str) -> Result<PathBuf, Error> {
    let resolved = dunce::canonicalize(root.join(name)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::Missing
        } else {
            Error::Installation
        }
    })?;
    if resolved.parent() != Some(root) || !resolved.is_file() {
        return Err(Error::Installation);
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_plugin_api::{Dependency, Identity};
    use std::fs;

    fn manifest() -> Manifest {
        let identity = Identity::elastic();
        Manifest {
            id: identity.id,
            name: "Elasticsearch".into(),
            version: "0.1.0".into(),
            protocol_version: identity.protocol_version,
            capabilities: identity.capabilities,
            executable: format!("neruvik-elastic{}", std::env::consts::EXE_SUFFIX),
            permissions: vec![],
            dependencies: vec![],
        }
    }

    fn write_manifest(root: &Path, manifest: &Manifest) {
        fs::write(
            root.join("neruvik-elastic.json"),
            serde_json::to_vec(manifest).unwrap(),
        )
        .unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_bundle_loads_the_manifest_from_resources() {
        let root = tempfile::tempdir().unwrap();
        let contents = root.path().join("Neruvik.app/Contents");
        let binaries = contents.join("MacOS");
        let resources = contents.join("Resources");
        fs::create_dir_all(&binaries).unwrap();
        fs::create_dir_all(&resources).unwrap();
        let manifest = manifest();
        fs::write(binaries.join(&manifest.executable), "").unwrap();
        write_manifest(&resources, &manifest);
        assert!(Installation::load(&binaries, &BundledPlugin::elastic(), &[]).is_ok());

        fs::remove_file(resources.join("neruvik-elastic.json")).unwrap();
        write_manifest(root.path(), &manifest);
        std::os::unix::fs::symlink(
            root.path().join("neruvik-elastic.json"),
            resources.join("neruvik-elastic.json"),
        )
        .unwrap();
        assert!(matches!(
            Installation::load(&binaries, &BundledPlugin::elastic(), &[]),
            Err(Error::Installation)
        ));
    }

    #[test]
    fn only_the_approved_slot_and_launcher_are_accepted() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic(), &[]),
            Err(Error::Missing)
        ));
        let mut manifest = manifest();
        fs::write(root.path().join(&manifest.executable), "").unwrap();
        write_manifest(root.path(), &manifest);
        assert!(Installation::load(root.path(), &BundledPlugin::elastic(), &[]).is_ok());
        manifest.protocol_version += 1;
        write_manifest(root.path(), &manifest);
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic(), &[]),
            Err(Error::Incompatible)
        ));
        manifest.protocol_version -= 1;
        manifest.executable = "../neruvik-elastic".into();
        write_manifest(root.path(), &manifest);
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic(), &[]),
            Err(Error::Installation)
        ));
    }

    #[test]
    fn validates_required_installations_and_their_dependencies() -> Result<(), Error> {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut entry = manifest();
        entry.dependencies = vec![Dependency {
            id: "test.peer".into(),
            version: "^1.2".into(),
        }];
        fs::write(root.join(&entry.executable), "").unwrap();
        write_manifest(root, &entry);
        let identity = Identity {
            id: "test.peer".into(),
            protocol_version: entry.protocol_version,
            capabilities: vec![],
        };
        let mut peer = Manifest {
            id: identity.id.clone(),
            name: "Peer".into(),
            version: "2.0.0".into(),
            protocol_version: identity.protocol_version,
            capabilities: vec![],
            executable: format!("peer{}", std::env::consts::EXE_SUFFIX),
            permissions: vec![],
            dependencies: vec![],
        };
        let registered = [BundledPlugin::new("peer", identity)];
        let plugin = BundledPlugin::elastic();
        let load = || Installation::load(root, &plugin, &registered);
        let peer_path = root.join("peer.json");
        assert_eq!(load().err(), Some(ManifestError::MissingDependency.into()));
        fs::write(root.join(&peer.executable), "").unwrap();
        fs::write(&peer_path, serde_json::to_vec(&peer).unwrap()).unwrap();
        assert_eq!(load().err(), Some(ManifestError::DependencyVersion.into()));
        peer.version = "1.2.3".into();
        peer.dependencies = vec![Dependency {
            id: entry.id,
            version: "*".into(),
        }];
        fs::write(&peer_path, serde_json::to_vec(&peer).unwrap()).unwrap();
        assert_eq!(load().err(), Some(ManifestError::DependencyCycle.into()));
        peer.dependencies.clear();
        fs::write(&peer_path, serde_json::to_vec(&peer).unwrap()).unwrap();
        load()?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn both_manifest_and_executable_must_stay_inside_the_trusted_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let manifest = manifest();
        let manifest_path = root.path().join("neruvik-elastic.json");
        std::os::unix::fs::symlink(outside.path(), &manifest_path).unwrap();
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic(), &[]),
            Err(Error::Installation)
        ));
        fs::remove_file(manifest_path).unwrap();
        write_manifest(root.path(), &manifest);
        std::os::unix::fs::symlink(outside.path(), root.path().join(manifest.executable)).unwrap();
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic(), &[]),
            Err(Error::Installation)
        ));
    }
}
