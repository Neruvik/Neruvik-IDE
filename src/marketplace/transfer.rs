use super::catalog::{self, Format, MAX_CATALOG, MAX_PACKAGE, NativeKind, Source, SourceKind};
use super::store::{Package, Store, Subscription, io_error};
use neruvik_plugin_host::{BundledPlugin, Error};
use reqwest::blocking::{Client, Response};
use reqwest::header::{ACCEPT, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use sha2::{Digest as _, Sha256};
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::{NamedTempFile, TempDir};
use url::Url;

const CREDENTIAL_SERVICE: &str = "neruvik-marketplace";
const BUFFER: usize = 64 * 1024;

pub(super) fn set_token(source: &Source, token: &str) -> Result<(), String> {
    let entry = crate::credentials::entry(CREDENTIAL_SERVICE, &source.credential_account())?;
    entry.set_password(token).map_err(|error| error.to_string())
}

pub(super) fn remove_token(source: &Source) -> Result<(), String> {
    if !source.authenticated {
        return Ok(());
    }
    let entry = crate::credentials::entry(CREDENTIAL_SERVICE, &source.credential_account())?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn token(source: &Source) -> Result<Option<String>, String> {
    if !source.authenticated {
        return Ok(None);
    }
    let entry = crate::credentials::entry(CREDENTIAL_SERVICE, &source.credential_account())?;
    entry
        .get_password()
        .map(Some)
        .map_err(|error| t!("marketplace.error.credentials", error = error).into_owned())
}

pub(super) fn client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Neruvik-IDE marketplace")
        .build()
        .map_err(network)
}

pub(super) fn refresh(
    store: &mut Store,
    client: &Client,
    sub: &Subscription,
) -> Result<(), String> {
    if sub.source.kind == SourceKind::Local {
        let data = read_limited(File::open(catalog_path(&sub.source)).map_err(io_error)?)?;
        let verified = catalog::verify(&sub.source, &data)?;
        store.replace(sub.id, &verified, None, None)
    } else {
        refresh_https(store, client, sub)
    }
}

fn refresh_https(store: &mut Store, client: &Client, sub: &Subscription) -> Result<(), String> {
    let credential = token(&sub.source)?;
    let request = catalog_request(client, sub, credential.as_deref())?;
    let response = request.send().map_err(network)?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED && sub.has_catalog {
        return store.checked(sub.id, None);
    }
    let response = successful(response)?;
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let etag = header(ETAG);
    let modified = header(LAST_MODIFIED);
    let catalog = catalog::verify(&sub.source, &read_limited(response)?)?;
    store.replace(sub.id, &catalog, etag.as_deref(), modified.as_deref())
}

fn catalog_request(
    client: &Client,
    sub: &Subscription,
    credential: Option<&str>,
) -> Result<reqwest::blocking::RequestBuilder, String> {
    let url = catalog::remote_url(&sub.source.catalog)?;
    let mut request = github_file_request(client, url);
    if let Some(value) = sub.etag.as_ref() {
        request = request.header(IF_NONE_MATCH, value);
    }
    if let Some(value) = sub.modified.as_ref() {
        request = request.header(IF_MODIFIED_SINCE, value);
    }
    if let Some(value) = credential {
        request = request.bearer_auth(value);
    }
    Ok(request)
}

fn github_file_request(client: &Client, url: Url) -> reqwest::blocking::RequestBuilder {
    let contents = url.host_str() == Some("api.github.com") && url.path().contains("/contents/");
    let request = client.get(url);
    if contents {
        request.header(ACCEPT, "application/vnd.github.raw+json")
    } else {
        request
    }
}

fn read_limited(input: impl io::Read) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    input
        .take(MAX_CATALOG + 1)
        .read_to_end(&mut data)
        .map_err(io_error)?;
    if data.len() as u64 > MAX_CATALOG {
        return Err(t!("marketplace.error.size").into_owned());
    }
    Ok(data)
}

fn catalog_path(source: &Source) -> PathBuf {
    let path = PathBuf::from(&source.catalog);
    if path.is_dir() {
        path.join("catalog.json")
    } else {
        path
    }
}

fn local_path(source: &Source, artifact: &str) -> Result<PathBuf, String> {
    let catalog_file = dunce::canonicalize(catalog_path(source)).map_err(io_error)?;
    let directory = catalog_file.parent().ok_or_else(artifact_error)?;
    let resolved = dunce::canonicalize(directory.join(catalog::local_artifact(artifact)?))
        .map_err(io_error)?;
    if !resolved.starts_with(directory) || !resolved.is_file() {
        return Err(artifact_error());
    }
    Ok(resolved)
}

fn artifact_error() -> String {
    t!("marketplace.error.artifact").into_owned()
}

fn package_path(cache: &Path, package: &Package) -> Result<PathBuf, String> {
    let hash = &package.release.sha256;
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'f' | b'0'..=b'9'))
    {
        return Err(artifact_error());
    }
    Ok(cache.join("packages").join(hash))
}

pub(super) fn cache_package(
    cache: &Path,
    client: &Client,
    package: &Package,
) -> Result<(), String> {
    package.release.compatibility()?;
    let path = package_path(cache, package)?;
    if existing_package(cache, package).is_ok() {
        return Ok(());
    }
    let directory = path.parent().ok_or_else(artifact_error)?;
    fs::create_dir_all(directory).map_err(io_error)?;
    let mut download = NamedTempFile::new_in(directory).map_err(io_error)?;
    if package.source.kind == SourceKind::Local {
        let path = local_path(&package.source, &package.release.artifact)?;
        hash_copy(
            File::open(path).map_err(io_error)?,
            &mut download,
            &package.release.sha256,
        )?;
    } else {
        let url = catalog::remote_url(&package.release.artifact)?;
        let response = download_https(client, &package.source, url)?;
        hash_copy(response, &mut download, &package.release.sha256)?;
    }
    download.as_file().sync_all().map_err(io_error)?;
    download
        .persist(path)
        .map_err(|failure| io_error(failure.error))?;
    Ok(())
}

fn download_https(client: &Client, source: &Source, url: Url) -> Result<Response, String> {
    let credential = if allows_token(source, &url)? {
        token(source)?
    } else {
        None
    };
    let mut request = github_file_request(client, url);
    if let Some(value) = credential {
        request = request.bearer_auth(value);
    }
    successful(request.send().map_err(network)?)
}

pub(super) fn allows_token(source: &Source, url: &Url) -> Result<bool, String> {
    Ok(source.authenticated && url.origin() == catalog::remote_url(&source.catalog)?.origin())
}

fn successful(response: Response) -> Result<Response, String> {
    if response.status() != reqwest::StatusCode::OK {
        return Err(t!("marketplace.error.http", status = response.status()).into_owned());
    }
    Ok(response)
}

fn network(error: reqwest::Error) -> String {
    error.without_url().to_string()
}

fn hash_copy(
    mut source: impl io::Read,
    mut output: impl io::Write,
    expected: &str,
) -> Result<(), String> {
    let mut hasher = Sha256::new();
    let mut remaining = MAX_PACKAGE;
    let mut data = vec![0; BUFFER];
    loop {
        let count = source.read(&mut data).map_err(io_error)?;
        if count == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(count as u64)
            .ok_or_else(|| t!("marketplace.error.size").into_owned())?;
        let bytes = &data[..count];
        hasher.update(bytes);
        output.write_all(bytes).map_err(io_error)?;
    }
    if catalog::hex(&hasher.finalize()) != expected {
        return Err(t!("marketplace.error.hash").into_owned());
    }
    Ok(())
}

fn existing_package(cache: &Path, package: &Package) -> Result<File, String> {
    let path = package_path(cache, package)?;
    let mut file = File::open(path).map_err(io_error)?;
    hash_copy(&mut file, io::sink(), &package.release.sha256)?;
    file.rewind().map_err(io_error)?;
    Ok(file)
}

pub(super) enum Runtime {
    Vsix(crate::extension_host::vsix::Extension),
    Native(NativeKind, BundledPlugin),
}

pub(super) struct Prepared {
    pub runtime: Runtime,
    pub directory: TempDir,
    pub release: catalog::Release,
}

pub(super) fn prepare(cache: &Path, package: &Package) -> Result<Prepared, String> {
    package.release.compatibility()?;
    let archive = File::open(package_path(cache, package)?).map_err(io_error)?;
    let directory = TempDir::new_in(cache).map_err(io_error)?;
    let runtime = match package.release.format {
        Format::Vsix => {
            let mut verified = tempfile::tempfile_in(directory.path()).map_err(io_error)?;
            hash_copy(archive, &mut verified, &package.release.sha256)?;
            verified.rewind().map_err(io_error)?;
            Runtime::Vsix(
                crate::extension_host::vsix::stage_marketplace(
                    verified,
                    directory.path(),
                    &package.release.id,
                    &package.release.version.to_string(),
                )
                .map_err(io_error)?,
            )
        }
        Format::Native => stage_native(archive, directory.path(), &package.release)?,
    };
    Ok(Prepared {
        runtime,
        directory,
        release: package.release.clone(),
    })
}

fn stage_native(
    archive: File,
    directory: &Path,
    release: &catalog::Release,
) -> Result<Runtime, String> {
    let kind = release
        .native_kind()
        .ok_or_else(|| t!("marketplace.error.capability").into_owned())?;
    let basename = kind.basename();
    let executable = format!("{basename}{}", std::env::consts::EXE_SUFFIX);
    let mut output = File::create_new(directory.join(&executable)).map_err(io_error)?;
    // Verify the exact bytes that are moved into the execution slot.
    hash_copy(archive, &mut output, &release.sha256)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        output
            .set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(io_error)?;
    }
    let manifest = neruvik_plugin_api::Manifest {
        id: release.id.clone(),
        protocol_version: release
            .protocol_version
            .ok_or_else(|| t!("marketplace.error.protocol").into_owned())?,
        capabilities: release.capabilities.clone(),
        name: release.name.clone(),
        version: release.version.to_string(),
        executable,
        permissions: release.permissions.clone(),
        dependencies: release.dependencies.clone(),
    };
    let document = serde_json::to_vec(&manifest).map_err(|error| error.to_string())?;
    fs::write(directory.join(format!("{basename}.json")), document).map_err(io_error)?;
    let plugin = kind.registration(release);
    plugin
        .validate_installation(directory)
        .map_err(|error| native_error(&error))?;
    Ok(Runtime::Native(kind, plugin))
}

pub(super) fn native_error(error: &Error) -> String {
    match error {
        Error::Manifest(error) => crate::native_plugins::manifest_error(*error),
        Error::Missing | Error::Installation => t!("marketplace.error.artifact").into_owned(),
        Error::Incompatible => t!("marketplace.error.protocol").into_owned(),
        _ => t!("marketplace.error.native_start").into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::AUTHORIZATION;

    #[test]
    fn conditional_private_requests_set_validators_and_request_the_raw_catalog()
    -> Result<(), String> {
        let reader = client()?;
        let source = Source {
            catalog: "https://api.github.com/repos/example/private/contents/catalog.json".into(),
            authenticated: true,
            ..Source::default()
        };
        let sub = Subscription {
            id: 1,
            source,
            etag: Some("\"last-verified\"".into()),
            modified: Some("Mon, 14 Dec 2026 10:00:00 GMT".into()),
            checked: 1,
            has_catalog: true,
            error: None,
        };
        let public = catalog_request(&reader, &sub, None)?
            .build()
            .map_err(network)?;
        assert!(!public.headers().contains_key(AUTHORIZATION));
        let auth = catalog_request(&reader, &sub, Some("fixture"))?
            .build()
            .map_err(network)?;
        assert_eq!(auth.headers()[AUTHORIZATION], "Bearer fixture");
        assert_eq!(auth.headers()[IF_NONE_MATCH], "\"last-verified\"");
        assert_eq!(
            auth.headers()[IF_MODIFIED_SINCE],
            "Mon, 14 Dec 2026 10:00:00 GMT"
        );
        assert_eq!(auth.headers()[ACCEPT], "application/vnd.github.raw+json");
        Ok(())
    }
}
