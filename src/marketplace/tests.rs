use super::store::{Permit, Store};
use super::{catalog, transfer, worker};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use catalog::{Catalog, Format, NativeKind, Release, Source, SourceKind, hex};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use zip::{ZipWriter, write::SimpleFileOptions};

const ID: &str = "example.lint";

fn vsix(directory: &Path, filename: &str, version: u64) -> Result<Release, String> {
    let path = directory.join(filename);
    let version = semver::Version::new(version, 0, 0);
    make_vsix(&path, &version).map_err(|error| error.to_string())?;
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    Ok(Release {
        id: ID.into(),
        publisher: "example".into(),
        name: "Fixture Lint".into(),
        summary: "Offline diagnostics package".into(),
        version,
        format: Format::Vsix,
        artifact: filename.into(),
        sha256: hex(&Sha256::digest(bytes)),
        platform: None,
        arch: None,
        protocol_version: None,
        capabilities: vec!["javascript.diagnostics".into()],
        permissions: vec![],
        dependencies: vec![],
    })
}

fn make_vsix(path: &Path, version: &semver::Version) -> io::Result<()> {
    let mut zip = ZipWriter::new(fs::File::create(path)?);
    let package = json!({
        "publisher": "example", "name": "lint", "version": version.to_string(), "main": "./index.cjs",
        "activationEvents": ["onLanguage:javascript"]
    });
    zip.start_file("extension/package.json", SimpleFileOptions::default())?;
    serde_json::to_writer(&mut zip, &package)?;
    zip.start_file("extension/index.cjs", SimpleFileOptions::default())?;
    zip.write_all(b"exports.activate = () => {};")?;
    zip.finish()?;
    Ok(())
}

fn signer(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("test signer")
}

fn source(directory: &Path, name: &str, key: &Ed25519KeyPair) -> Source {
    Source {
        name: name.into(),
        kind: SourceKind::Local,
        catalog: directory.to_string_lossy().into_owned(),
        public_key: STANDARD.encode(key.public_key().as_ref()),
        authenticated: false,
    }
}

fn catalog(revision: u32, release: Release) -> Catalog {
    Catalog {
        schema: 1,
        revision,
        releases: vec![release],
    }
}

fn write_catalog(directory: &Path, key: &Ed25519KeyPair, catalog: &Catalog) -> Result<(), String> {
    let payload = serde_json::to_vec(catalog).map_err(|error| error.to_string())?;
    let signed = json!({
        "payload": STANDARD.encode(&payload),
        "signature": STANDARD.encode(key.sign(&payload).as_ref())
    });
    fs::write(directory.join("catalog.json"), signed.to_string()).map_err(|error| error.to_string())
}

pub(crate) fn seed_ui(profile: &Path) -> Result<(), String> {
    let db = profile.join("marketplace/catalog.sqlite3");
    let store = Store::open(&db)?;
    let directory = db.parent().expect("marketplace path");
    let key = signer(1);
    let release = vsix(directory, "fixture.vsix", 1)?;
    // The test app imports this source with its startup refresh.
    write_catalog(directory, &key, &catalog(1, release))?;
    store
        .subscribe(&source(directory, "QA fixture", &key))
        .map(drop)
}

pub(crate) fn seed_sdk_ui(profile: &Path, binary: &Path) -> Result<(), String> {
    let db = profile.join("marketplace/catalog.sqlite3");
    let store = Store::open(&db)?;
    let directory = db.parent().expect("marketplace path");
    let key = signer(1);
    let release = sdk_release(&fs::read(binary).map_err(super::store::io_error)?);
    fs::copy(binary, directory.join(&release.artifact)).map_err(super::store::io_error)?;
    write_catalog(directory, &key, &catalog(1, release))?;
    store
        .subscribe(&source(directory, "QA fixture", &key))
        .map(drop)
}

pub(crate) fn seed_database_ui(profile: &Path, kind: neruvik_database::Kind) -> Result<(), String> {
    let workers = std::env::var_os("NERUVIK_QA_DATABASE_PLUGIN_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug"),
        PathBuf::from,
    );
    let basename = kind.executable();
    let manifest =
        fs::read(workers.join(format!("{basename}.json"))).map_err(super::store::io_error)?;
    let manifest: neruvik_plugin_api::Manifest =
        serde_json::from_slice(&manifest).map_err(|error| error.to_string())?;
    let binary = fs::read(workers.join(&manifest.executable)).map_err(super::store::io_error)?;
    let release = Release {
        id: manifest.id,
        publisher: "neruvik".into(),
        name: format!("{} QA Engine", kind.title()),
        summary: String::new(),
        version: semver::Version::parse(&manifest.version).map_err(|error| error.to_string())?,
        format: Format::Native,
        artifact: "worker.bin".into(),
        sha256: hex(&Sha256::digest(&binary)),
        platform: Some(std::env::consts::OS.into()),
        arch: Some(std::env::consts::ARCH.into()),
        protocol_version: Some(manifest.protocol_version),
        capabilities: manifest.capabilities,
        permissions: manifest.permissions,
        dependencies: manifest.dependencies,
    };
    let db = profile.join("marketplace/catalog.sqlite3");
    let store = Store::open(&db)?;
    let directory = db.parent().expect("marketplace path");
    let key = signer(1);
    fs::write(directory.join(&release.artifact), binary).map_err(super::store::io_error)?;
    write_catalog(directory, &key, &catalog(1, release))?;
    store
        .subscribe(&source(directory, "QA fixture", &key))
        .map(drop)
}

/// Subscribes to a catalog that offers the example plugin with run targets.
pub(crate) fn seed_run_targets_ui(profile: &Path) -> Result<(), String> {
    use super::store::io_error;
    let workers = std::env::var_os("NERUVIK_QA_TARGETS_PLUGIN_DIR")
        .ok_or("Set NERUVIK_QA_TARGETS_PLUGIN_DIR as docs/qa/README.md says")?;
    let name = format!("neruvik-example-target{}", std::env::consts::EXE_SUFFIX);
    let binary = fs::read(PathBuf::from(workers).join(name)).map_err(io_error)?;
    let release = Release {
        id: "example.run-target".into(),
        name: "Example targets".into(),
        summary: "Runs programs in a small wrapper".into(),
        capabilities: vec![neruvik_plugin_api::targets::CAPABILITY.into()],
        ..sdk_release(&binary)
    };
    let db = profile.join("marketplace/catalog.sqlite3");
    let store = Store::open(&db)?;
    let directory = db.parent().expect("marketplace path");
    let key = signer(1);
    fs::write(directory.join(&release.artifact), binary).map_err(io_error)?;
    write_catalog(directory, &key, &catalog(1, release))?;
    store
        .subscribe(&source(directory, "QA fixture", &key))
        .map(drop)
}

fn sdk_release(binary: &[u8]) -> Release {
    Release {
        id: "example.echo".into(),
        publisher: "example".into(),
        name: "SDK Echo Fixture".into(),
        summary: String::new(),
        version: semver::Version::new(1, 0, 0),
        format: Format::Native,
        artifact: "worker.bin".into(),
        sha256: hex(&Sha256::digest(binary)),
        platform: Some(std::env::consts::OS.into()),
        arch: Some(std::env::consts::ARCH.into()),
        protocol_version: Some(neruvik_plugin_api::VERSION),
        capabilities: vec!["example/echo".into()],
        permissions: vec![],
        dependencies: vec![],
    }
}

pub(crate) fn counter_catalog(profile: &Path) -> Result<(PathBuf, String), String> {
    use super::store::io_error;
    if let Some(directory) = std::env::var_os("NERUVIK_QA_COUNTER_CATALOG") {
        let directory = dunce::canonicalize(directory).map_err(io_error)?;
        let key = fs::read_to_string(directory.join("public-key.txt")).map_err(io_error)?;
        return Ok((directory.join("catalog.json"), key.trim().to_owned()));
    }

    let executable = std::env::current_exe().map_err(io_error)?;
    let name = format!("counter{}", std::env::consts::EXE_SUFFIX);
    let binary = executable
        .ancestors()
        .map(|dir| dir.join("examples").join(&name))
        .find(|path| path.is_file())
        .ok_or(
            "Build the Counter example with cargo build -p neruvik-plugin-sdk --example counter",
        )?;
    let directory = profile.join("counter-source");
    fs::create_dir(&directory).map_err(io_error)?;
    let bytes = fs::read(binary).map_err(io_error)?;
    let mut release = sdk_release(&bytes);
    release.id = "example.counter".into();
    release.name = "SDK Counter".into();
    release.version = semver::Version::new(0, 1, 0);
    release.capabilities = vec![neruvik_plugin_api::ui::CAPABILITY.into()];
    fs::write(directory.join(&release.artifact), bytes).map_err(io_error)?;
    let key = signer(1);
    write_catalog(&directory, &key, &catalog(1, release))?;
    let public = STANDARD.encode(key.public_key().as_ref());
    Ok((directory.join("catalog.json"), public))
}

#[test]
fn signed_local_source_is_available_after_offline_restart_and_rejects_bad_refreshes()
-> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = temp.path();
    let signer_key = signer(1);
    let first = vsix(root, "first.vsix", 1)?;
    write_catalog(root, &signer_key, &catalog(2, first.clone()))?;
    let db = root.join("cache/catalog.sqlite3");
    let mut store = Store::open(&db)?;
    store.subscribe(&source(root, "Local", &signer_key))?;
    let subscription = store.sources()?.remove(0);
    let client = transfer::client()?;
    transfer::refresh(&mut store, &client, &subscription)?;
    assert!(store.sources()?[0].has_catalog);
    for (key, revision) in [(signer(2), 3), (signer(1), 1)] {
        write_catalog(root, &key, &catalog(revision, first.clone()))?;
        assert!(transfer::refresh(&mut store, &client, &subscription).is_err());
    }
    fs::remove_file(root.join("catalog.json")).map_err(|error| error.to_string())?;
    assert!(transfer::refresh(&mut store, &client, &subscription).is_err());
    drop(store);
    assert_eq!(
        Store::open(&db)?.snapshot()?.releases[0].release.sha256,
        first.sha256
    );
    Ok(())
}

#[test]
fn install_update_and_rollback_ask_again_before_another_version_runs() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = temp.path();
    let cache = root.join("cache");
    let key = signer(1);
    let mut store = Store::open(&cache.join("catalog.sqlite3"))?;
    store.subscribe(&source(root, "Local", &key))?;
    let subscription = store.sources()?.remove(0);
    let client = transfer::client()?;
    for version in [1, 2] {
        let filename = format!("release-{version}.vsix");
        let release = vsix(root, &filename, version)?;
        let sha256 = release.sha256.clone();
        write_catalog(
            root,
            &key,
            &catalog(u32::try_from(version).expect("fixture revision"), release),
        )?;
        transfer::refresh(&mut store, &client, &subscription)?;
        assert_eq!(store.snapshot()?.updates().len(), usize::from(version == 2));
        let selection = store.snapshot()?.releases.remove(0);
        worker::install(&store, &cache, &client, &selection)?;
        let installed = store.installations()?.remove(0);
        assert_eq!(installed.package.release.version.major, version);
        assert_eq!(installed.permit(), Permit::Waiting, "version {version}");
        assert!(worker::prepare_activation(&store, &cache, &selection).is_err());
        assert!(store.allow(ID, "another package").is_err());
        store.allow(ID, &sha256)?;
        assert_eq!(store.installations()?[0].permit(), Permit::On);
        assert!(matches!(
            worker::prepare_activation(&store, &cache, &selection)?.runtime,
            transfer::Runtime::Vsix(_)
        ));
    }
    let installed = store.installations()?.remove(0);
    let previous = installed.previous.clone().expect("rollback target");
    assert_eq!(previous.release.version.major, 1);
    let mut impostor = installed.package;
    impostor.source.public_key = "different key".into();
    impostor.release.version.major = 3;
    assert!(store.validate_upgrade(&impostor).is_err());
    store.disable(ID)?;
    assert_eq!(store.installations()?[0].permit(), Permit::Off);
    store.rollback(ID, &previous)?;
    let rolled_back = store.installations()?.remove(0);
    assert_eq!(rolled_back.package.release.version.major, 1);
    assert_eq!(rolled_back.permit(), Permit::Waiting);
    store.remove(ID)?;
    assert!(store.installations()?.is_empty());
    Ok(())
}

#[test]
fn turning_a_vscode_extension_on_turns_the_other_one_off() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = temp.path();
    let store = Store::open(&root.join("catalog.sqlite3"))?;
    let release = vsix(root, "fixture.vsix", 1)?;
    let mut package = super::store::Package {
        subscription: 1,
        source: source(root, "Local", &signer(1)),
        release,
    };
    let native = super::store::Package {
        release: sdk_release(b"fixture"),
        ..package.clone()
    };
    store.save_package(&native)?;
    store.allow(&native.release.id, &native.release.sha256)?;
    let sha256 = package.release.sha256.clone();
    for id in ["example.first", "example.second"] {
        package.release.id = id.into();
        store.save_package(&package)?;
        store.allow(id, &sha256)?;
    }
    let on: Vec<_> = store
        .installations()?
        .into_iter()
        .filter(|entry| entry.permit() == Permit::On)
        .map(|entry| entry.package.release.id)
        .collect();
    assert_eq!(on, ["example.echo", "example.second"]);
    Ok(())
}

#[test]
fn installations_of_single_projects_become_one_that_waits_for_consent() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = temp.path();
    let path = root.join("catalog.sqlite3");
    let db = rusqlite::Connection::open(&path).map_err(super::store::sql)?;
    db.execute_batch(
        "CREATE TABLE installation (
           project TEXT NOT NULL, plugin TEXT NOT NULL, current TEXT NOT NULL, previous TEXT,
           disabled INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(project, plugin)
         );",
    )
    .map_err(super::store::sql)?;
    for (project, version) in [("/first", 1), ("/second", 2)] {
        let package = super::store::Package {
            subscription: 1,
            source: source(root, "Local", &signer(1)),
            release: vsix(root, "fixture.vsix", version)?,
        };
        let package = serde_json::to_string(&package).map_err(|error| error.to_string())?;
        db.execute(
            "INSERT INTO installation(project, plugin, current) VALUES (?1, ?2, ?3)",
            [project, ID, &package],
        )
        .map_err(super::store::sql)?;
    }
    drop(db);
    for _ in 0..2 {
        let installed = Store::open(&path)?.installations()?;
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].package.release.version.major, 2);
        assert_eq!(installed[0].permit(), Permit::Waiting);
    }
    Ok(())
}

#[test]
fn an_incomplete_or_unverified_artifact_never_becomes_an_installation() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = temp.path();
    let output = root.join("cache");
    let key = signer(1);
    let mut store = Store::open(&output.join("catalog.sqlite3"))?;
    let release = vsix(root, "fixture.vsix", 1)?;
    write_catalog(root, &key, &catalog(1, release))?;
    store.subscribe(&source(root, "Local", &key))?;
    let client = transfer::client()?;
    let subscription = store.sources()?.remove(0);
    transfer::refresh(&mut store, &client, &subscription)?;
    let selection = store.snapshot()?.releases.remove(0);
    fs::write(root.join("fixture.vsix"), b"Incomplete response")
        .map_err(|error| error.to_string())?;
    assert!(worker::install(&store, &output, &client, &selection).is_err());
    assert!(store.installations()?.is_empty());
    assert!(
        !output
            .join("packages")
            .join(selection.release.sha256)
            .exists()
    );
    Ok(())
}

#[test]
fn private_tokens_are_scoped_to_the_origin_of_the_subscribed_catalog() -> Result<(), String> {
    let source = Source {
        name: "Private catalog".into(),
        kind: SourceKind::GitHubRepository,
        catalog: "https://api.github.com/repos/example/private/contents/catalog.json".into(),
        public_key: STANDARD.encode(signer(1).public_key().as_ref()),
        authenticated: true,
    };
    source.validate()?;
    for (url, expected) in [
        ("https://api.github.com/another/signed/artifact", true),
        ("https://api.github.com:443/signed/artifact", true),
        ("https://api.github.com:444/signed/artifact", false),
        (
            "https://raw.githubusercontent.com/example/private/main/file",
            false,
        ),
    ] {
        assert_eq!(
            transfer::allows_token(&source, &catalog::remote_url(url)?)?,
            expected
        );
    }
    let public = Source {
        authenticated: false,
        ..source
    };
    assert!(!transfer::allows_token(
        &public,
        &catalog::remote_url(&public.catalog)?
    )?);
    Ok(())
}

#[test]
fn the_marketplace_only_accepts_native_capabilities_supported_by_the_ide() {
    let identity = neruvik_plugin_api::Identity::elastic();
    let mut candidate = Release {
        id: identity.id,
        publisher: "neruvik".into(),
        name: "Elasticsearch".into(),
        summary: String::new(),
        version: semver::Version::new(1, 0, 0),
        format: Format::Native,
        artifact: "worker.bin".into(),
        sha256: "1".repeat(64),
        platform: Some(std::env::consts::OS.into()),
        arch: Some(std::env::consts::ARCH.into()),
        protocol_version: Some(identity.protocol_version),
        capabilities: identity.capabilities,
        permissions: vec![],
        dependencies: vec![],
    };
    assert!(candidate.compatibility().is_ok());
    candidate.protocol_version = Some(identity.protocol_version + 1);
    assert!(candidate.compatibility().is_err());
    candidate.id = "neruvik.git".into();
    candidate.protocol_version = Some(identity.protocol_version);
    assert!(candidate.compatibility().is_err());
    candidate.format = Format::Vsix;
    candidate.protocol_version = None;
    candidate.capabilities.clear();
    assert!(candidate.compatibility().is_err());
    let mut sdk = sdk_release(b"fixture");
    assert!(sdk.compatibility().is_ok());
    sdk.capabilities.push("example/echo".into());
    assert!(sdk.compatibility().is_err());
    sdk.capabilities = vec![neruvik_plugin_api::EXECUTE.into()];
    assert!(sdk.compatibility().is_err());
    sdk.capabilities = vec![neruvik_plugin_api::ui::CAPABILITY.into()];
    assert!(sdk.compatibility().is_ok());
    let fields = neruvik_plugin_api::ui::FIELDS_CAPABILITY.to_owned();
    sdk.capabilities.push(fields.clone());
    assert!(sdk.compatibility().is_ok());
    sdk.capabilities = vec![fields];
    assert!(sdk.compatibility().is_err(), "there is no panel");
    sdk.capabilities = vec![neruvik_plugin_api::ui::CAPABILITY.into()];
    sdk.arch = None;
    assert!(sdk.compatibility().is_err());
}

#[test]
fn sdk_registration_requires_a_verified_selection_and_valid_declarations() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(super::store::io_error)?;
    let root = temp.path();
    let cache = root.join("cache");
    let binary = b"fixture";
    let mut release = sdk_release(binary);
    fs::write(root.join(&release.artifact), binary).map_err(super::store::io_error)?;
    let key = signer(1);
    let mut store = Store::open(&cache.join("catalog.sqlite3"))?;
    store.subscribe(&source(root, "Local", &key))?;
    let subscription = store.sources()?.remove(0);
    let client = transfer::client()?;
    write_catalog(root, &signer(2), &catalog(1, release.clone()))?;
    assert!(transfer::refresh(&mut store, &client, &subscription).is_err());
    assert!(store.snapshot()?.releases.is_empty());

    release
        .permissions
        .push(neruvik_plugin_api::Permission::Network);
    write_catalog(root, &key, &catalog(1, release.clone()))?;
    transfer::refresh(&mut store, &client, &subscription)?;
    let selection = store.snapshot()?.releases.remove(0);
    assert!(worker::install(&store, &cache, &client, &selection).is_err());
    assert!(store.installations()?.is_empty());

    release.permissions.clear();
    write_catalog(root, &key, &catalog(2, release))?;
    transfer::refresh(&mut store, &client, &subscription)?;
    assert!(worker::install(&store, &cache, &client, &selection).is_err());
    let approved = store.snapshot()?.releases.remove(0);
    assert!(worker::prepare_activation(&store, &cache, &approved).is_err());
    worker::install(&store, &cache, &client, &approved)?;
    assert!(worker::prepare_activation(&store, &cache, &approved).is_err());
    store.allow("example.echo", &approved.release.sha256)?;
    assert!(worker::prepare_activation(&store, &cache, &selection).is_err());
    let staged = worker::prepare_activation(&store, &cache, &approved)?;
    let transfer::Runtime::Native(NativeKind::Sdk, registration) = staged.runtime else {
        return Err("Expected a generic SDK registration".into());
    };
    assert_eq!(registration.id(), "example.echo");
    let exe = format!("neruvik-sdk-plugin{}", std::env::consts::EXE_SUFFIX);
    assert_eq!(
        fs::read(staged.directory.path().join(exe)).map_err(super::store::io_error)?,
        binary
    );
    store.disable("example.echo")?;
    assert!(worker::prepare_activation(&store, &cache, &approved).is_err());
    store.allow("example.echo", &approved.release.sha256)?;
    let cached = cache.join("packages").join(&approved.release.sha256);
    fs::write(cached, b"changed after installation").map_err(super::store::io_error)?;
    assert!(worker::prepare_activation(&store, &cache, &approved).is_err());
    Ok(())
}

#[test]
fn a_signed_elasticsearch_package_mounts_through_the_native_host() -> Result<(), String> {
    let Some(directory) = std::env::var_os("NERUVIK_QA_ELASTIC_PLUGIN_DIR") else {
        return Ok(());
    };
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = temp.path();
    let cache = root.join("cache");
    let executable = format!("neruvik-elastic{}", std::env::consts::EXE_SUFFIX);
    let bytes =
        fs::read(Path::new(&directory).join(&executable)).map_err(|error| error.to_string())?;
    fs::write(root.join(&executable), &bytes).map_err(|error| error.to_string())?;
    let identity = neruvik_plugin_api::Identity::elastic();
    let release = Release {
        id: identity.id,
        publisher: "neruvik".into(),
        name: "Elasticsearch".into(),
        summary: String::new(),
        version: semver::Version::new(1, 0, 0),
        format: Format::Native,
        artifact: executable,
        sha256: hex(&Sha256::digest(bytes)),
        platform: Some(std::env::consts::OS.into()),
        arch: Some(std::env::consts::ARCH.into()),
        protocol_version: Some(identity.protocol_version),
        capabilities: identity.capabilities,
        permissions: vec![neruvik_plugin_api::Permission::Network],
        dependencies: vec![],
    };
    let key = signer(1);
    let mut store = Store::open(&cache.join("catalog.sqlite3"))?;
    store.subscribe(&source(root, "Local", &key))?;
    let subscription = store.sources()?.remove(0);
    write_catalog(root, &key, &catalog(1, release))?;
    let client = transfer::client()?;
    transfer::refresh(&mut store, &client, &subscription)?;
    let selection = store.snapshot()?.releases.remove(0);
    worker::install(&store, &cache, &client, &selection)?;
    let plugin = transfer::prepare(&cache, &selection)?;
    assert!(matches!(
        plugin.runtime,
        transfer::Runtime::Native(NativeKind::Elastic, _)
    ));
    let manifest = fs::read(plugin.directory.path().join("neruvik-elastic.json"))
        .map_err(|error| error.to_string())?;
    let manifest: neruvik_plugin_api::Manifest =
        serde_json::from_slice(&manifest).map_err(|error| error.to_string())?;
    assert_eq!(manifest.permissions, plugin.release.permissions);
    let host = neruvik_plugin_host::Host::installed_at(plugin.directory.path().to_owned());
    let view = host
        .client()
        .mount_view(&neruvik_plugin_api::ui::Mount {
            view: neruvik_plugin_api::elastic::NAVIGATION_VIEW.into(),
            locale: "en".into(),
        })
        .map_err(crate::elasticsearch::plugin_error)?;
    assert_eq!(view.id, neruvik_plugin_api::elastic::NAVIGATION_VIEW);
    Ok(())
}

#[test]
fn the_list_has_an_installed_plugin_before_the_page_goes_to_it() -> Result<(), String> {
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let store = Store::open(&directory.path().join("catalog.sqlite3"))?;
    let seen = std::cell::RefCell::new(Vec::new());
    let installed = worker::Event::Installed("example.plugin".into());
    worker::report(&store, Ok(Some(installed)), &|event| {
        seen.borrow_mut().push(match event {
            worker::Event::Snapshot(_) => "list",
            worker::Event::Installed(_) => "installed",
            worker::Event::Error(_) | worker::Event::Prepared { .. } => "other",
        });
    });
    assert_eq!(*seen.borrow(), ["list", "installed"]);
    Ok(())
}
