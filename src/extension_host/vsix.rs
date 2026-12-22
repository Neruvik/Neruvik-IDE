use serde::Deserialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_FILES: usize = 20_000;

#[derive(Clone, Debug)]
pub(crate) struct Extension {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub entry: PathBuf,
    #[cfg(all(feature = "marketplace", test))]
    pub(super) version: Option<String>,
    #[cfg(all(feature = "marketplace", not(test)))]
    version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    publisher: String,
    name: String,
    #[cfg(feature = "marketplace")]
    version: Option<String>,
    display_name: Option<String>,
    main: Option<String>,
    #[serde(default)]
    activation_events: Vec<String>,
    #[serde(rename = "type")]
    module_type: Option<String>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        t!("extension.error.package").into_owned(),
    )
}

fn unsafe_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        t!("extension.error.path").into_owned(),
    )
}

fn unsupported_entry() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        t!("extension.error.entry").into_owned(),
    )
}

fn size_limit() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        t!("extension.error.package_size").into_owned(),
    )
}

impl Extension {
    fn read(path: &Path) -> io::Result<Self> {
        let root = dunce::canonicalize(path)?;
        let mut bytes = Vec::new();
        let manifest_path =
            dunce::canonicalize(root.join("package.json")).map_err(|_| invalid())?;
        if !manifest_path.starts_with(&root) || !manifest_path.is_file() {
            return Err(unsafe_path());
        }
        File::open(manifest_path)?
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(size_limit());
        }
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        let valid_id = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        if !valid_id(&manifest.publisher) || !valid_id(&manifest.name) {
            return Err(invalid());
        }
        if !manifest
            .activation_events
            .iter()
            .any(|event| event == "onLanguage:javascript")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                t!("extension.error.activation").into_owned(),
            ));
        }
        let id = format!("{}.{}", manifest.publisher, manifest.name).to_ascii_lowercase();
        let _ = safe_relative(&id)?;
        let main = manifest.main.as_deref().ok_or_else(unsupported_entry)?;
        let main = safe_relative(main.strip_prefix("./").unwrap_or(main))?;
        let entry = root.join(main);
        let entry = dunce::canonicalize(entry).map_err(|_| unsupported_entry())?;
        if !entry.starts_with(&root) || !entry.is_file() {
            return Err(unsafe_path());
        }
        match entry.extension().and_then(|part| part.to_str()) {
            Some("cjs") => {}
            Some("js") if manifest.module_type.as_deref() != Some("module") => {}
            _ => return Err(unsupported_entry()),
        }
        Ok(Self {
            id,
            name: manifest.display_name.unwrap_or(manifest.name),
            root,
            entry,
            #[cfg(feature = "marketplace")]
            version: manifest.version,
        })
    }
}

/// Validate platform-independent paths before joining them to an extraction directory.
fn safe_relative(name: &str) -> io::Result<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || ["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            || part.chars().any(char::is_control)
            || device
        {
            return Err(unsafe_path());
        }
        path.push(part);
    }
    Ok(path)
}

fn directory(root: &Path) -> PathBuf {
    root.join(neruvik::DATA_DIR).join("extensions")
}

pub(super) fn installed(project: &Path) -> Vec<Extension> {
    let Ok(dir) = installed_directory(project) else {
        return Vec::new();
    };
    let mut extensions: Vec<_> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                return None;
            }
            let extension = Extension::read(&entry.path()).ok()?;
            (name == extension.id.as_str() && extension.root.parent() == Some(&dir))
                .then_some(extension)
        })
        .collect();
    extensions.sort_by(|first, second| first.id.cmp(&second.id));
    extensions
}

pub(super) fn install(project: &Path, path: &Path) -> io::Result<Extension> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_PACKAGE_BYTES {
        return Err(size_limit());
    }
    fs::create_dir_all(directory(project))?;
    let dir = installed_directory(project)?;
    let staging = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(&dir)?;
    let package = staging.path().join("extension");
    let archive = ZipArchive::new(file).map_err(|_| invalid())?;
    unpack(archive, staging.path())?;
    let extension = Extension::read(&package)?;
    let destination = dir.join(&extension.id);
    if fs::symlink_metadata(&destination).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            t!("extension.error.already_installed", name = extension.id).into_owned(),
        ));
    }
    let new_entry = extension
        .entry
        .strip_prefix(&extension.root)
        .map_err(|_| unsafe_path())?;
    let entry = destination.join(new_entry);
    fs::rename(package, &destination)?;
    Ok(Extension {
        root: destination,
        entry,
        ..extension
    })
}

/// Extracts an already verified VSIX for explicit execution in this project.
///
/// # Errors
/// Returns an error if extraction fails or the manifest does not match the catalog.
#[cfg(feature = "marketplace")]
pub(crate) fn stage_marketplace(
    file: File,
    directory: &Path,
    id: &str,
    version: &str,
) -> io::Result<Extension> {
    if file.metadata()?.len() > MAX_PACKAGE_BYTES {
        return Err(size_limit());
    }
    unpack(ZipArchive::new(file).map_err(|_| invalid())?, directory)?;
    let extension = Extension::read(&directory.join("extension"))?;
    if extension.id != id || extension.version.as_deref() != Some(version) {
        return Err(invalid());
    }
    Ok(extension)
}

fn installed_directory(project: &Path) -> io::Result<PathBuf> {
    let path = dunce::canonicalize(directory(project))?;
    if !path.starts_with(dunce::canonicalize(project)?) {
        return Err(unsafe_path());
    }
    Ok(path)
}

fn unpack(mut archive: ZipArchive<File>, staging: &Path) -> io::Result<()> {
    if archive.len() > MAX_FILES {
        return Err(size_limit());
    }
    let mut remaining = MAX_PACKAGE_BYTES;
    for index in 0..archive.len() {
        let mut item = archive.by_index(index).map_err(|_| invalid())?;
        let name = item.name().map_err(|_| unsafe_path())?;
        let path = safe_relative(name.strip_suffix('/').unwrap_or(name.as_ref()))?;
        if item.enclosed_name().is_none()
            || item
                .unix_mode()
                .is_some_and(|mode| !matches!(mode & 0o170_000, 0 | 0o040_000 | 0o100_000))
        {
            return Err(unsafe_path());
        }
        if !path.starts_with("extension") {
            continue;
        }
        let path = staging.join(path);
        if item.is_dir() {
            fs::create_dir_all(path)?;
        } else {
            if item.size() > remaining {
                return Err(size_limit());
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
            let written = io::copy(&mut item.by_ref().take(remaining + 1), &mut file)?;
            remaining = remaining.checked_sub(written).ok_or_else(size_limit)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn package(root: &Path, main: &str, extra: Option<&str>) -> io::Result<PathBuf> {
        let path = root.join("fixture.vsix");
        let mut archive = ZipWriter::new(File::create(&path)?);
        archive.start_file("extension/package.json", SimpleFileOptions::default())?;
        archive.write_all(&serde_json::to_vec(&serde_json::json!({
            "publisher": "example", "name": "live-lint", "main": main,
            "activationEvents": ["onLanguage:javascript"]
        }))?)?;
        archive.start_file("extension/index.cjs", SimpleFileOptions::default())?;
        archive.write_all(b"exports.activate = () => {};")?;
        if let Some(extra) = extra {
            archive.start_file(extra, SimpleFileOptions::default())?;
            archive.write_all(b"unexpected archive entry")?;
        }
        archive.finish()?;
        Ok(path)
    }

    #[test]
    fn install_valid_package_and_reject_invalid_entries() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        for (main, extra) in [
            ("./index.cjs", Some("extension/../../escape")),
            ("./index.cjs", Some("extension/drive:name")),
            ("./index.cjs", Some("extension/CON.txt")),
            ("../index.cjs", None),
            ("./missing.cjs", None),
        ] {
            let path = package(root, main, extra)?;
            assert!(install(root, &path).is_err(), "accepted {main} {extra:?}");
            assert!(installed(root).is_empty());
        }

        let path = package(root, "./index.cjs", None)?;
        let mut archive =
            ZipWriter::new_append(OpenOptions::new().read(true).write(true).open(&path)?)?;
        archive.add_symlink(
            "extension/link.cjs",
            "index.cjs",
            SimpleFileOptions::default(),
        )?;
        archive.finish()?;
        assert!(install(root, &path).is_err());
        assert!(!root.join("escape").exists());

        let extension = install(root, &package(root, "./index.cjs", None)?)?;
        assert_eq!(extension.id, "example.live-lint");
        assert!(extension.entry.starts_with(&extension.root));
        assert_eq!(installed(root).len(), 1);
        assert!(install(root, &path).is_err());
        assert_eq!(installed(root).len(), 1);
        Ok(())
    }
}
