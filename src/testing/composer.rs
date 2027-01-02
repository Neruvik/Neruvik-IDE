//! Where Composer puts packages in a project.

use std::path::{Component, Path};

/// A setting of `composer.json`. The project is not trusted: nothing here may look like an option
/// or lead out of it.
fn inside(directory: &str) -> bool {
    let mut parts = Path::new(directory).components();
    !directory.starts_with('-') && parts.all(|part| matches!(part, Component::Normal(_)))
}

fn setting(settings: &serde_json::Value, name: &str) -> Option<String> {
    settings["config"][name]
        .as_str()
        .map(|value| value.trim_end_matches('/').to_owned())
}

fn settings(root: &Path) -> serde_json::Value {
    crate::workspace::read_json(&root.join("composer.json")).unwrap_or_default()
}

/// The directory of the installed packages, relative to the project.
pub(super) fn vendor(root: &Path) -> String {
    setting(&settings(root), "vendor-dir")
        .filter(|directory| inside(directory))
        .unwrap_or_else(|| "vendor".into())
}

/// The version of an installed package, such as `(5, 4)`.
pub(super) fn installed(root: &Path, package: &str) -> Option<(u32, u32)> {
    let file = root.join(vendor(root)).join("composer/installed.json");
    let installed: serde_json::Value = crate::workspace::read_json(&file).ok()?;
    // Composer 1 wrote the list alone.
    let packages = installed["packages"].as_array().or(installed.as_array())?;
    let mut packages = packages.iter();
    let found = packages.find(|found| found["name"].as_str() == Some(package))?;
    let version = found["version"].as_str()?.trim_start_matches('v');
    let mut numbers = version.split(['.', '-']);
    let major = numbers.next()?.parse().ok()?;
    Some((major, numbers.next()?.parse().ok()?))
}

/// The directory of the programs of packages, relative to the project.
pub(super) fn bin(root: &Path) -> String {
    let settings = settings(root);
    let directory = setting(&settings, "bin-dir").map_or_else(
        || setting(&settings, "vendor-dir").map(|vendor| format!("{vendor}/bin")),
        |bin| {
            let vendor = setting(&settings, "vendor-dir").unwrap_or_else(|| "vendor".into());
            Some(bin.replace("{$vendor-dir}", &vendor))
        },
    );
    directory
        .filter(|directory| inside(directory))
        .unwrap_or_else(|| "vendor/bin".into())
}
