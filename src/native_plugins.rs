pub(super) mod languages;

use neruvik_plugin_api::Permission;
use neruvik_plugin_host::{BundledPlugin, Host, ManifestError};

pub(super) fn bundled(plugin: BundledPlugin, enabled: bool) -> Host {
    let dependencies = [
        BundledPlugin::elastic(),
        http_registration(),
        framework_registration(),
        watch_registration(),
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
