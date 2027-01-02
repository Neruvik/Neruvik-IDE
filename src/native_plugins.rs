pub(super) mod languages;

use neruvik_plugin_api::{Identity, Permission};
use neruvik_plugin_host::{BundledPlugin, Host, ManifestError};

pub(super) fn bundled(plugin: BundledPlugin, enabled: bool) -> Host {
    let dependencies = [
        BundledPlugin::elastic(),
        http_registration(),
        framework_registration(),
        watch_registration(),
        debugger_registration(),
    ]
    .into_iter()
    .chain(
        neruvik_database::Kind::ENGINES
            .into_iter()
            .filter(|kind| crate::database::plugin::enabled(*kind))
            .map(crate::database::plugin::registration),
    )
    .filter(|dependency| dependency.id() != plugin.id())
    .collect();
    Host::bundled_with_dependencies(plugin, enabled, dependencies)
}

pub(super) fn http_registration() -> BundledPlugin {
    use neruvik_http::transport;
    BundledPlugin::new(transport::PLUGIN, transport::identity())
        .with_permissions(&[Permission::Network])
        .with_environment(&[
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
        ])
}

pub(super) fn framework_registration() -> BundledPlugin {
    BundledPlugin::new(neruvik_framework::PLUGIN, neruvik_framework::identity())
        .with_permissions(&[Permission::WorkspaceRead])
}

pub(super) fn watch_registration() -> BundledPlugin {
    BundledPlugin::new(neruvik_watch::PLUGIN, neruvik_watch::identity())
        .with_permissions(&[Permission::WorkspaceRead])
}

pub(super) fn debugger_registration() -> BundledPlugin {
    BundledPlugin::new(neruvik_debugger::PLUGIN, neruvik_debugger::identity())
}

/// A plugin of this distribution that provides run targets or debuggers.
pub(super) struct Shipped {
    pub id: String,
    /// The name in the list of plugins, and in messages when the plugin cannot say its own.
    pub name: &'static str,
    pub host: Host,
}

/// The run target plugins that Neruvik ships: basename, ID and name. This list is the only place
/// that knows them.
const TARGETS: &[(&str, &str, &str)] = &[
    ("neruvik-docker", "neruvik.docker", "Docker"),
    (
        "neruvik-docker-compose",
        "neruvik.docker-compose",
        "Docker Compose",
    ),
    ("neruvik-ssh", "neruvik.ssh", "SSH"),
    ("neruvik-wsl", "neruvik.wsl", "WSL"),
];

/// The example of the SDK, for tests and QA. It is in no package.
const EXAMPLE_TARGET: (&str, &str, &str) = (
    "neruvik-example-target",
    "example.run-target",
    "Example targets",
);

/// The plugins with debuggers that Neruvik ships: basename, ID and name.
const DEBUGGERS: &[(&str, &str, &str)] = &[
    ("neruvik-debug-go", "neruvik.debug-go", "Go debugger"),
    ("neruvik-debug-php", "neruvik.debug-php", "PHP debugger"),
    (
        "neruvik-debug-python",
        "neruvik.debug-python",
        "Python debugger",
    ),
    ("neruvik-debug-rust", "neruvik.debug-rust", "Rust debugger"),
];

/// Where QA has the workers.
pub(super) fn qa_directory() -> Option<std::path::PathBuf> {
    // Release builds, which people use, do not look at the variable.
    if cfg!(any(test, debug_assertions)) {
        std::env::var_os("NERUVIK_QA_TARGETS_PLUGIN_DIR").map(std::path::PathBuf::from)
    } else {
        None
    }
}

/// The registered run target plugins with their hosts.
pub(super) fn targets() -> Vec<Shipped> {
    let example = qa_directory().is_some().then_some(&EXAMPLE_TARGET);
    let plugins = TARGETS.iter().chain(example);
    shipped(plugins, neruvik_plugin_api::targets::CAPABILITY)
}

/// The registered plugins with debuggers and their hosts.
pub(super) fn debuggers() -> Vec<Shipped> {
    shipped(DEBUGGERS.iter(), neruvik_plugin_api::debuggers::CAPABILITY)
}

fn shipped<'a>(
    plugins: impl Iterator<Item = &'a (&'static str, &'static str, &'static str)>,
    capability: &str,
) -> Vec<Shipped> {
    let directory = qa_directory();
    plugins
        .map(|&(basename, id, name)| {
            let identity = Identity {
                id: id.into(),
                protocol_version: neruvik_plugin_api::VERSION,
                capabilities: vec![capability.into()],
            };
            let registration = BundledPlugin::new(basename, identity);
            let host = match &directory {
                Some(directory) => Host::installed_bundled_at(registration, directory.clone()),
                None => bundled(registration, true),
            };
            Shipped {
                id: id.into(),
                name,
                host,
            }
        })
        .collect()
}

pub(super) fn manifest_error(error: ManifestError) -> String {
    let key = match error {
        ManifestError::Invalid => "native_plugin.manifest.invalid",
        ManifestError::PermissionNotAllowed => "native_plugin.manifest.permission",
        ManifestError::MissingDependency => "native_plugin.manifest.missing_dependency",
        ManifestError::DependencyVersion => "native_plugin.manifest.dependency_version",
        ManifestError::DependencyCycle => "native_plugin.manifest.dependency_cycle",
    };
    t!(key).into_owned()
}
