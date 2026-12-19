use neruvik_plugin_api::Manifest;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::{BundledPlugin, Error};

const MAX_MANIFEST: u64 = 8 * 1024;

pub(super) struct Installation {
    pub executable: PathBuf,
    pub manifest: Manifest,
}

impl Installation {
    pub fn load(bin_directory: &Path, plugin: &BundledPlugin) -> Result<Self, Error> {
        let basename = plugin.basename;
        if basename.is_empty()
            || !basename
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(Error::Installation);
        }
        let root = dunce::canonicalize(bin_directory).map_err(|_| Error::Missing)?;
        let manifest_path = within(&root, &format!("{basename}.json"))?;
        let mut bytes = Vec::new();
        std::fs::File::open(manifest_path)
            .and_then(|file| file.take(MAX_MANIFEST + 1).read_to_end(&mut bytes))
            .map_err(|_| Error::Installation)?;
        if bytes.len() as u64 > MAX_MANIFEST {
            return Err(Error::Installation);
        }
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| Error::Installation)?;
        let expected = &plugin.identity;
        if manifest.id != expected.id
            || manifest.protocol_version != expected.protocol_version
            || manifest.capabilities != expected.capabilities
        {
            return Err(Error::Incompatible);
        }
        // Exactly one approved slot and one fixed launcher for this ID.
        let executable_name = format!("{basename}{}", std::env::consts::EXE_SUFFIX);
        if manifest.executable != executable_name || manifest.version.trim().is_empty() {
            return Err(Error::Installation);
        }
        let executable = within(&root, &executable_name)?;
        Ok(Self {
            executable,
            manifest,
        })
    }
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
    use neruvik_plugin_api::Identity;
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
        }
    }

    fn write_manifest(root: &Path, manifest: &Manifest) {
        fs::write(
            root.join("neruvik-elastic.json"),
            serde_json::to_vec(manifest).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn only_the_approved_slot_and_launcher_are_accepted() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic()),
            Err(Error::Missing)
        ));
        let mut manifest = manifest();
        fs::write(root.path().join(&manifest.executable), "").unwrap();
        write_manifest(root.path(), &manifest);
        assert!(Installation::load(root.path(), &BundledPlugin::elastic()).is_ok());
        manifest.protocol_version += 1;
        write_manifest(root.path(), &manifest);
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic()),
            Err(Error::Incompatible)
        ));
        manifest.protocol_version -= 1;
        manifest.executable = "../neruvik-elastic".into();
        write_manifest(root.path(), &manifest);
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic()),
            Err(Error::Installation)
        ));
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
            Installation::load(root.path(), &BundledPlugin::elastic()),
            Err(Error::Installation)
        ));
        fs::remove_file(manifest_path).unwrap();
        write_manifest(root.path(), &manifest);
        std::os::unix::fs::symlink(outside.path(), root.path().join(manifest.executable)).unwrap();
        assert!(matches!(
            Installation::load(root.path(), &BundledPlugin::elastic()),
            Err(Error::Installation)
        ));
    }
}
