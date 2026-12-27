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
